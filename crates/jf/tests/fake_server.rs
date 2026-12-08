//! The client against a fake Jellyfin: a tiny HTTP server on localhost answering with responses shaped like 10.10's,
//! recording what it was asked. Checks the things that break quietly against a real server: the auth header on every
//! request, the token after sign-in, Quick Connect's POST with a GET fallback for older servers, and that a
//! revoked token comes back as [`Unauthorized`].

use std::sync::{Arc, Mutex};

use kipper_jf::client::{ItemQuery, Unauthorized};
use kipper_jf::{Client, Device};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Debug)]
struct Asked {
    method: String,
    path: String,
    auth: String,
    body: String,
}

/// What the fake answers a request with: status and JSON body.
fn answer(method: &str, path: &str, auth: &str, old_server: bool) -> (u16, String) {
    let signed_in = auth.contains("Token=\"tok-123\"");
    let route = path.split('?').next().unwrap_or("");
    match (method, route) {
        ("GET", "/System/Info/Public") => (200, r#"{"ServerName":"Attic","Version":"10.10.3","Id":"srv1"}"#.into()),
        ("GET", "/Users/Public") => (200, r#"[{"Name":"Zoey","Id":"u1","PrimaryImageTag":"av1","HasPassword":true}]"#.into()),
        ("POST", "/Users/AuthenticateByName") => {
            (200, r#"{"User":{"Name":"Zoey","Id":"u1"},"AccessToken":"tok-123","ServerId":"srv1"}"#.into())
        }
        ("POST", "/QuickConnect/Initiate") if old_server => (405, String::new()),
        ("POST" | "GET", "/QuickConnect/Initiate") => (200, r#"{"Authenticated":false,"Secret":"sec","Code":"123456"}"#.into()),
        ("GET", "/QuickConnect/Connect") => (200, r#"{"Authenticated":true,"Secret":"sec","Code":"123456"}"#.into()),
        ("POST", "/Users/AuthenticateWithQuickConnect") => {
            (200, r#"{"User":{"Name":"Zoey","Id":"u1"},"AccessToken":"tok-123","ServerId":"srv1"}"#.into())
        }
        (_, _) if !signed_in => (401, String::new()),
        ("GET", "/UserViews") => (
            200,
            r#"{"Items":[{"Id":"lib1","Name":"Anime","Type":"CollectionFolder","CollectionType":"tvshows","ImageTags":{"Primary":"p"}}],"TotalRecordCount":1}"#.into(),
        ),
        ("GET", "/Items") => (
            200,
            r#"{"Items":[{"Id":"s1","Name":"Iron Meridian","Type":"Series","ChildCount":3,"RecursiveItemCount":36,
                "ImageTags":{"Primary":"p1","Logo":"l1"},"BackdropImageTags":["b1"],"UserData":{"UnplayedItemCount":5}}],
                "TotalRecordCount":214,"StartIndex":0}"#
                .into(),
        ),
        _ => (404, String::new()),
    }
}

/// Starts the fake on a free port: its address, and what it gets asked.
async fn fake(old_server: bool) -> (String, Arc<Mutex<Vec<Asked>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 16384];
                let mut read = 0;
                // headers, then as much body as Content-Length says
                loop {
                    let n = socket.read(&mut buffer[read..]).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    read += n;
                    let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if read >= end + 4 + length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or("").split(' ');
                let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let auth = lines.find_map(|l| l.strip_prefix("authorization: ").or(l.strip_prefix("Authorization: "))).unwrap_or("").to_string();
                let (status, json) = answer(&method, &path, &auth, old_server);
                seen.lock().unwrap().push(Asked { method, path, auth, body: body.to_string() });
                let reason = match status {
                    200 => "OK",
                    401 => "Unauthorized",
                    405 => "Method Not Allowed",
                    _ => "Not Found",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (address, log)
}

fn device() -> Device {
    Device { id: "kipper-test".into(), name: "Test TV".into(), version: "0.1.0".into() }
}

#[tokio::test]
async fn signing_in_by_password_then_browsing_carries_the_token() {
    let (address, log) = fake(false).await;
    let client = Client::new(&address, device()).unwrap();
    let info = client.public_info().await.unwrap();
    assert_eq!((info.server_name.as_str(), info.version.as_str()), ("Attic", "10.10.3"));
    let users = client.public_users().await.unwrap();
    assert_eq!(users[0].name, "Zoey");
    let session = client.authenticate_by_name("Zoey", "hunter2").await.unwrap();
    assert_eq!(session.token, "tok-123");
    let client = client.with_session(session);
    let views = client.views().await.unwrap();
    assert_eq!(views[0].collection_type.as_deref(), Some("tvshows"));
    let page = client
        .items(&ItemQuery { include_item_types: Some("Series".into()), recursive: true, limit: Some(50), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(page.total_record_count, 214);
    assert_eq!(page.items[0].user_data.as_ref().unwrap().unplayed_item_count, Some(5));

    let asked = log.lock().unwrap().clone();
    assert!(asked.iter().all(|a| a.auth.starts_with("MediaBrowser Client=\"Kipper\"")), "every request names the client");
    assert!(asked.iter().all(|a| !a.path.contains("api_key")), "never the token in the address");
    let sign_in = asked.iter().find(|a| a.path == "/Users/AuthenticateByName").unwrap();
    assert!(sign_in.body.contains("\"Pw\":\"hunter2\"") && !sign_in.auth.contains("Token="));
    let items = asked.iter().find(|a| a.path.starts_with("/Items?")).unwrap();
    assert!(items.auth.contains("Token=\"tok-123\""));
    assert!(items.path.contains("recursive=true") && items.path.contains("userId=u1"));
}

#[tokio::test]
async fn quick_connect_posts_and_falls_back_to_get_on_older_servers() {
    for old in [false, true] {
        let (address, log) = fake(old).await;
        let client = Client::new(&address, device()).unwrap();
        let code = client.quick_connect_initiate().await.unwrap();
        assert_eq!(code.code, "123456");
        assert!(client.quick_connect_poll(&code.secret).await.unwrap().authenticated);
        let session = client.authenticate_with_quick_connect(&code.secret).await.unwrap();
        assert_eq!(session.user_name, "Zoey");
        let methods: Vec<String> =
            log.lock().unwrap().iter().filter(|a| a.path == "/QuickConnect/Initiate").map(|a| a.method.clone()).collect();
        assert_eq!(methods, if old { vec!["POST", "GET"] } else { vec!["POST"] });
    }
}

#[tokio::test]
async fn a_refused_token_is_told_apart_from_other_errors() {
    let (address, _log) = fake(false).await;
    let client = Client::new(&address, device())
        .unwrap()
        .with_session(kipper_jf::Session { user_id: "u1".into(), user_name: "Zoey".into(), token: "revoked".into() });
    let error = client.views().await.unwrap_err();
    assert!(error.downcast_ref::<Unauthorized>().is_some(), "got {error:#}");
}
