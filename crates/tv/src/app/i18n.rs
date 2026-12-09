//! The interface's language. Screens write their text in English, wrapped in a lookup: `t("Continue watching")`, or
//! `tr!("Season {}", n)` for text with values in it. The table below has every key in the other five languages, and
//! English is what shows for anything it lacks. The language is a global read as each frame draws, so a change in
//! Settings shows everywhere at once: screens keep keys (or a [`Text`]), never words already translated. It's the
//! TV's own menu language unless Settings say otherwise.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::{self, Display, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{LazyLock, OnceLock};


/// The languages the interface is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lang {
    En,
    Es,
    /// Brazilian Portuguese
    Pt,
    Fr,
    De,
    It,
}

impl Lang {
    /// In the table's order.
    pub const ALL: [Lang; 6] = [Lang::En, Lang::Es, Lang::Pt, Lang::Fr, Lang::De, Lang::It];

    /// What the setting stores.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Pt => "pt",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::It => "it",
        }
    }

    /// Its name in itself.
    pub fn endonym(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
            Lang::Pt => "Português",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
            Lang::It => "Italiano",
        }
    }


    /// The language of a locale ("pt-BR", "en_US", "es"), when the interface has it.
    pub fn from_code(code: &str) -> Option<Lang> {
        let language = code.split(['-', '_']).next()?.trim().to_ascii_lowercase();
        Lang::ALL.into_iter().find(|lang| lang.code() == language)
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::En as u8);

/// The language the interface is in now.
pub fn lang() -> Lang {
    Lang::ALL[CURRENT.load(Ordering::Relaxed) as usize]
}

/// The TV's menu language, read once (English when the interface hasn't got it, or it can't be read).
pub fn tv_lang() -> Lang {
    static TV: OnceLock<Lang> = OnceLock::new();
    *TV.get_or_init(|| crate::platform::ui_locale().as_deref().and_then(Lang::from_code).unwrap_or(Lang::En))
}

/// Puts the interface in the language a setting names: "auto", or anything it doesn't know, is the TV's.
pub fn apply(setting: &str) {
    let lang = Lang::from_code(setting).unwrap_or_else(tv_lang);
    CURRENT.store(lang as u8, Ordering::Relaxed);
    eprintln!("kipper: interface in {} (the TV's in {})", lang.code(), tv_lang().code());
}

/// `key` in the interface's language: from the table, else the key itself (English, or a key it lacks).
pub fn t(key: &str) -> &str {
    translate(lang(), key)
}

fn translate(lang: Lang, key: &str) -> &str {
    match lang {
        Lang::En => key,
        _ => TABLE.get(key).map_or(key, |row| row[lang as usize]),
    }
}

/// `template` with each `{}` replaced by the next of `args`: what [`tr!`] does after the lookup.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut args = args.iter();
    let mut rest = template;
    while let Some(at) = rest.find("{}") {
        out.push_str(&rest[..at]);
        if let Some(arg) = args.next() {
            let _ = write!(out, "{arg}");
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
}

/// A key with `{}` where values go, looked up and filled in: `tr!("Season {}", 2)` is "Temporada 2" in Spanish.
macro_rules! tr {
    ($key:literal $(, $arg:expr)* $(,)?) => {
        $crate::app::i18n::fill($crate::app::i18n::t($key), &[$(&$arg as &dyn ::std::fmt::Display),*])
    };
}
pub(crate) use tr;

/// Whether a count takes the singular key ("{} season"): 1, and in French 0 as well.
pub fn singular(count: u32) -> bool {
    singular_in(lang(), count)
}

fn singular_in(lang: Lang, count: u32) -> bool {
    match lang {
        Lang::Fr => count <= 1,
        _ => count == 1,
    }
}

/// A date the short way: 04/10/25, the month first in English (10/04/25), with dots in German (04.10.25).
#[allow(dead_code)] // for air and premiere dates (iteration 2)
pub fn short_date(year: i32, month: u32, day: u32) -> String {
    short_date_in(lang(), year, month, day)
}

#[allow(dead_code)] // for air and premiere dates (iteration 2)
fn short_date_in(lang: Lang, year: i32, month: u32, day: u32) -> String {
    let year = year.rem_euclid(100);
    match lang {
        Lang::En => format!("{month:02}/{day:02}/{year:02}"),
        Lang::De => format!("{day:02}.{month:02}.{year:02}"),
        _ => format!("{day:02}/{month:02}/{year:02}"),
    }
}

/// A number with one decimal and the language's decimal mark: "4.8", "4,8".
pub fn one_decimal(value: f32) -> String {
    let text = format!("{value:.1}");
    if lang() == Lang::En { text } else { text.replace('.', ",") }
}

/// Text kept to draw later: a key, looked up each time it's drawn (so it follows the language), or text that isn't
/// ours to translate (a show's title, a genre, an error from the network).
#[derive(Clone, Debug, PartialEq)]
pub enum Text {
    Key(&'static str),
    Plain(String),
}

impl Text {
    /// What it says in the interface's language now.
    pub fn get(&self) -> Cow<'_, str> {
        match self {
            Text::Key(key) => Cow::Borrowed(t(key)),
            Text::Plain(text) => Cow::Borrowed(text),
        }
    }
}

/// In English, for the log. It also makes a [`Text`] an error the worker can hand the screen to show in its language.
impl Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Text::Key(key) => f.write_str(key),
            Text::Plain(text) => f.write_str(text),
        }
    }
}

/// The table, by key.
static TABLE: LazyLock<HashMap<&'static str, &'static [&'static str; 6]>> =
    LazyLock::new(|| ENTRIES.iter().map(|row| (row[0], row)).collect());

/// Each key (English) with its Spanish (Latin America), Brazilian Portuguese, French, German and Italian.
#[rustfmt::skip]
static ENTRIES: &[[&str; 6]] = &[
    // the dialog
    ["OK", "Aceptar", "OK", "OK", "OK", "OK"],
    ["Cancel", "Cancelar", "Cancelar", "Annuler", "Abbrechen", "Annulla"],
    // signing in
    ["Sign in", "Inicia sesión", "Faça login", "Connectez-vous", "Melde dich an", "Accedi"],
    ["The code expired. Press OK to get a new one.", "El código caducó. Pulsa OK para pedir otro.",
        "O código expirou. Pressione OK para gerar outro.", "Le code a expiré. Appuyez sur OK pour en obtenir un autre.",
        "Der Code ist abgelaufen. Drücke OK für einen neuen.", "Il codice è scaduto. Premi OK per riceverne un altro."],
    // the profiles
    ["Exit the app?", "¿Salir de la aplicación?", "Sair do aplicativo?", "Quitter l’application\u{a0}?", "App beenden?", "Uscire dall’app?"],
    ["Sign Out", "Cerrar Sesión", "Sair da conta", "Se déconnecter", "Abmelden", "Esci dall’account"],
    ["Are you sure you want to sign out?", "¿Estás seguro de que quieres cerrar sesión?", "Tem certeza de que quer sair da conta?",
        "Voulez-vous vraiment vous déconnecter\u{a0}?", "Möchtest du dich wirklich abmelden?", "Vuoi davvero uscire dall’account?"],
    // the on-screen keyboard
    ["space", "espacio", "espaço", "espace", "Leerzeichen", "spazio"],
    ["Shift", "Mayús", "Shift", "Maj", "Shift", "Shift"],
    // the top bar
    ["Home", "Inicio", "Início", "Accueil", "Startseite", "Home"],
    ["Series", "Series", "Séries", "Séries", "Serien", "Serie"],
    ["Music", "Música", "Música", "Musique", "Musik", "Musica"],
    ["Search", "Buscar", "Buscar", "Rechercher", "Suchen", "Cerca"],
    ["Settings", "Ajustes", "Configurações", "Paramètres", "Einstellungen", "Impostazioni"],
    ["Exit", "Salir", "Sair", "Quitter", "Beenden", "Esci"],
    ["AM", "a. m.", "AM", "AM", "AM", "AM"],
    ["PM", "p. m.", "PM", "PM", "PM", "PM"],
    // when a simulcast episode came out: the date, the hour and the minutes
    ["{}, {}:{} AM", "{}, {}:{} a. m", "{}, {}:{} AM", "{} {}:{} AM", "{}, {}:{} AM", "{}, {}:{} AM"],
    ["{}, {}:{} PM", "{}, {}:{} p. m", "{}, {}:{} PM", "{} {}:{} PM", "{}, {}:{} PM", "{}, {}:{} PM"],
    // home rows
    ["Continue watching", "Seguir viendo", "Continuar assistindo", "Continuer à regarder", "Weiterschauen", "Continua a guardare"],
    // facts about a show or an episode
    ["S{}", "T{}", "T{}", "S{}", "S{}", "S{}"],
    ["E{}", "E{}", "E{}", "É{}", "F{}", "E{}"],
    ["Artist", "Artista", "Artista", "Artiste", "Künstler", "Artista"],
    ["{} season", "{} temporada", "{} temporada", "{} saison", "{} Staffel", "{} stagione"],
    ["{} seasons", "{} temporadas", "{} temporadas", "{} saisons", "{} Staffeln", "{} stagioni"],
    ["{} episode", "{} episodio", "{} episódio", "{} épisode", "{} Folge", "{} episodio"],
    ["{} episodes", "{} episodios", "{} episódios", "{} épisodes", "{} Folgen", "{} episodi"],
    ["{} min", "{} min", "{} min", "{} min", "{} Min.", "{} min"],
    ["{} min left", "Quedan {} min", "Restam {} min", "Encore {} min", "Noch {} Min.", "Ancora {} min"],
    // the eyebrow over a title
    ["SERIES", "SERIES", "SÉRIE", "SÉRIE", "SERIE", "SERIE"],
    ["ARTIST", "ARTISTA", "ARTISTA", "ARTISTE", "KÜNSTLER", "ARTISTA"],
    ["EPISODE", "EPISODIO", "EPISÓDIO", "ÉPISODE", "FOLGE", "EPISODIO"],
    // lists and grids
    ["Empty", "Vacío", "Vazio", "Vide", "Leer", "Vuoto"],
    ["Couldn’t load", "No se pudo cargar", "Não foi possível carregar", "Impossible de charger", "Laden fehlgeschlagen", "Impossibile caricare"],
    ["All", "Todo", "Todos", "Tous", "Alle", "Tutti"],
    // a show's page
    ["Mark as watched", "Marcar como visto", "Marcar como assistido", "Marquer comme vu", "Als gesehen markieren", "Segna come visto"],
    ["Watch", "Ver", "Assistir", "Regarder", "Ansehen", "Guarda"],
    ["Continue", "Continuar", "Continuar", "Reprendre", "Fortsetzen", "Continua"],
    ["Watch {}", "Ver {}", "Assistir {}", "Regarder {}", "{} ansehen", "Guarda {}"],
    ["Continue {}", "Continuar {}", "Continuar {}", "Reprendre {}", "{} fortsetzen", "Continua {}"],
    ["Season {}", "Temporada {}", "Temporada {}", "Saison {}", "Staffel {}", "Stagione {}"],
    ["Press Back to return.", "Pulsa Atrás para volver.", "Pressione Voltar para retornar.", "Appuyez sur Retour pour revenir.",
        "Drücke Zurück, um zurückzukehren.", "Premi Indietro per tornare."],
    ["Mark season as watched", "Marcar temporada como vista", "Marcar temporada como assistida", "Marquer la saison comme vue",
        "Staffel als gesehen markieren", "Segna la stagione come vista"],
    ["Newest first", "Más recientes primero", "Mais recentes primeiro", "Plus récents d’abord", "Neueste zuerst", "Più recenti prima"],
    ["Oldest first", "Más antiguos primero", "Mais antigos primeiro", "Plus anciens d’abord", "Älteste zuerst", "Più vecchi prima"],
    // notices
    ["Something went wrong", "Ocurrió un error", "Ocorreu um erro", "Une erreur s’est produite", "Ein Fehler ist aufgetreten",
        "Si è verificato un errore"],
    ["Marked as watched", "Marcado como visto", "Marcado como assistido", "Marqué comme vu", "Als gesehen markiert", "Segnato come visto"],
    // settings
    ["Video quality", "Calidad de vídeo", "Qualidade do vídeo", "Qualité vidéo", "Videoqualität", "Qualità video"],
    ["Subtitles", "Subtítulos", "Legendas", "Sous-titres", "Untertitel", "Sottotitoli"],
    ["Previews", "Vistas previas", "Pré-visualizações", "Aperçus", "Vorschaubilder", "Anteprime"],
    ["Show “Skip intro”", "Mostrar «Saltar intro»", "Mostrar “Pular abertura”", "Afficher «\u{a0}Passer l’intro\u{a0}»",
        "„Intro überspringen“ anzeigen", "Mostra «Salta intro»"],
    ["Controls size", "Tamaño de los controles", "Tamanho dos controles", "Taille des commandes", "Größe der Steuerung",
        "Dimensione dei controlli"],
    ["First row", "Primera fila", "Primeira fileira", "Première rangée", "Erste Reihe", "Prima riga"],
    ["Interface", "Interfaz", "Interface", "Interface", "Oberfläche", "Interfaccia"],
    ["Clock", "Reloj", "Relógio", "Horloge", "Uhr", "Orologio"],
    ["Interface resolution", "Resolución de la interfaz", "Resolução da interface", "Résolution de l’interface",
        "Auflösung der Oberfläche", "Risoluzione dell’interfaccia"],
    ["Interface language", "Idioma de la interfaz", "Idioma da interface", "Langue de l’interface", "Sprache der Oberfläche",
        "Lingua dell’interfaccia"],
    ["HOME", "INICIO", "INÍCIO", "ACCUEIL", "STARTSEITE", "HOME"],
    ["DISPLAY", "PANTALLA", "TELA", "ÉCRAN", "BILDSCHIRM", "SCHERMO"],
    ["TOP BAR", "BARRA SUPERIOR", "BARRA SUPERIOR", "BARRE SUPÉRIEURE", "OBERE LEISTE", "BARRA SUPERIORE"],
    ["LANGUAGE", "IDIOMA", "IDIOMA", "LANGUE", "SPRACHE", "LINGUA"],
    ["ACCOUNT", "CUENTA", "CONTA", "COMPTE", "KONTO", "ACCOUNT"],
    ["Burned into the video (Hardsub)", "Incrustados en el vídeo (Hardsub)", "Gravadas no vídeo (Hardsub)",
        "Incrustés dans la vidéo (Hardsub)", "Ins Video eingebrannt (Hardsub)", "Impressi nel video (Hardsub)"],
    ["Drawn by the app (Softsub)", "Dibujados por la app (Softsub)", "Desenhadas pelo app (Softsub)", "Affichés par l’app (Softsub)",
        "Von der App gezeichnet (Softsub)", "Disegnati dall’app (Softsub)"],
    ["Yes", "Sí", "Sim", "Oui", "Ja", "Sì"],
    ["No", "No", "Não", "Non", "Nein", "No"],
    ["{} seconds", "{} segundos", "{} segundos", "{} secondes", "{} Sekunden", "{} secondi"],
    ["Suggestions", "Sugerencias", "Sugestões", "Suggestions", "Vorschläge", "Suggerimenti"],
    ["Full", "Completo", "Completa", "Complète", "Vollständig", "Completa"],
    ["Lite", "Ligero", "Leve", "Légère", "Schlank", "Leggera"],
    ["Normal", "Normal", "Normal", "Normale", "Normal", "Normale"],
    ["Small", "Pequeño", "Pequeno", "Petite", "Klein", "Piccola"],
    ["Large", "Grande", "Grande", "Grande", "Groß", "Grande"],
    ["Extra large", "Muy grande", "Muito grande", "Très grande", "Sehr groß", "Molto grande"],
    ["Subtitle size", "Tamaño de los subtítulos", "Tamanho das legendas", "Taille des sous-titres", "Untertitelgröße",
        "Dimensione dei sottotitoli"],
    ["Subtitle timing", "Sincronía de los subtítulos", "Sincronia das legendas", "Décalage des sous-titres",
        "Untertitel-Timing", "Sincronia dei sottotitoli"],
    ["In sync", "Sincronizados", "Sincronizadas", "Synchronisés", "Synchron", "Sincronizzati"],
    ["{} s earlier", "{} s antes", "{} s antes", "{} s plus tôt", "{} s früher", "{} s prima"],
    ["{} s later", "{} s después", "{} s depois", "{} s plus tard", "{} s später", "{} s dopo"],
    ["Detailed log", "Registro detallado", "Registro detalhado", "Journal détaillé", "Ausführliches Protokoll", "Registro dettagliato"],
    ["ADVANCED", "AVANZADO", "AVANÇADO", "AVANCÉ", "ERWEITERT", "AVANZATE"],
    ["24-hour", "24 horas", "24 horas", "24 heures", "24 Stunden", "24 ore"],
    ["12-hour (AM / PM)", "12 horas (a. m. / p. m.)", "12 horas (AM / PM)", "12 heures (AM / PM)", "12 Stunden (AM / PM)", "12 ore (AM / PM)"],
    ["1080p (recommended)", "1080p (recomendada)", "1080p (recomendada)", "1080p (recommandée)", "1080p (empfohlen)", "1080p (consigliata)"],
    ["Show", "Mostrar", "Mostrar", "Afficher", "Anzeigen", "Mostra"],
    ["Hide", "Ocultar", "Ocultar", "Masquer", "Ausblenden", "Nascondi"],
    ["TV language ({})", "Idioma de la TV ({})", "Idioma da TV ({})", "Langue de la TV ({})", "TV-Sprache ({})", "Lingua della TV ({})"],
    // the player's buttons, menus and notices
    ["Play", "Reproducir", "Reproduzir", "Lecture", "Abspielen", "Riproduci"],
    // signing in to Jellyfin
    ["Connect to your server", "Conéctate a tu servidor", "Conecte-se ao seu servidor",
        "Connectez-vous à votre serveur", "Mit deinem Server verbinden", "Collegati al tuo server"],
    ["Kipper plays your Jellyfin library. Pick a server on your network, or type its address.", "Kipper reproduce tu biblioteca de Jellyfin. Elige un servidor de tu red o escribe su dirección.", "O Kipper reproduz sua biblioteca do Jellyfin. Escolha um servidor da sua rede ou digite o endereço.",
        "Kipper lit votre bibliothèque Jellyfin. Choisissez un serveur de votre réseau ou saisissez son adresse.", "Kipper spielt deine Jellyfin-Bibliothek ab. Wähle einen Server in deinem Netzwerk oder gib seine Adresse ein.", "Kipper riproduce la tua libreria Jellyfin. Scegli un server della tua rete o digita il suo indirizzo."],
    ["ON YOUR NETWORK", "EN TU RED", "NA SUA REDE", "SUR VOTRE RÉSEAU", "IN DEINEM NETZWERK", "NELLA TUA RETE"],
    ["OR TYPE ITS ADDRESS", "O ESCRIBE SU DIRECCIÓN", "OU DIGITE O ENDEREÇO",
        "OU SAISISSEZ SON ADRESSE", "ODER GIB SEINE ADRESSE EIN", "O DIGITA IL SUO INDIRIZZO"],
    ["Server address, e.g. 192.168.1.10:8096", "Dirección del servidor, p. ej. 192.168.1.10:8096", "Endereço do servidor, ex.: 192.168.1.10:8096",
        "Adresse du serveur, p. ex. 192.168.1.10:8096", "Serveradresse, z. B. 192.168.1.10:8096", "Indirizzo del server, es. 192.168.1.10:8096"],
    ["Connect", "Conectar", "Conectar", "Se connecter", "Verbinden", "Connetti"],
    ["Connecting…", "Conectando…", "Conectando…", "Connexion…", "Verbinde…", "Connessione…"],
    ["Try the demo library", "Probar la biblioteca de demostración", "Experimentar a biblioteca de demonstração",
        "Essayer la bibliothèque de démo", "Demo-Bibliothek ausprobieren", "Prova la libreria demo"],
    ["No servers answered. Type the address below.", "Ningún servidor respondió. Escribe la dirección abajo.", "Nenhum servidor respondeu. Digite o endereço abaixo.",
        "Aucun serveur n’a répondu. Saisissez l’adresse ci-dessous.", "Kein Server hat geantwortet. Gib die Adresse unten ein.", "Nessun server ha risposto. Digita l’indirizzo qui sotto."],
    ["Press OK on the field, or just start typing.", "Pulsa OK en el campo o empieza a escribir.", "Pressione OK no campo ou comece a digitar.",
        "Appuyez sur OK sur le champ, ou commencez à taper.", "Drücke OK auf dem Feld oder fang einfach an zu tippen.", "Premi OK sul campo o inizia a digitare."],
    ["Type your server’s address first.", "Primero escribe la dirección de tu servidor.", "Digite primeiro o endereço do seu servidor.",
        "Saisissez d’abord l’adresse de votre serveur.", "Gib zuerst die Adresse deines Servers ein.", "Digita prima l’indirizzo del tuo server."],
    ["Couldn’t find Jellyfin at {}. Check the address and port.", "No se encontró Jellyfin en {}. Revisa la dirección y el puerto.",
        "Jellyfin não encontrado em {}. Confira o endereço e a porta.", "Jellyfin introuvable à {}. Vérifiez l’adresse et le port.",
        "Jellyfin unter {} nicht gefunden. Prüfe Adresse und Port.", "Jellyfin non trovato in {}. Controlla indirizzo e porta."],
    ["Couldn’t reach your server. Press OK to try again.", "No se pudo conectar con tu servidor. Pulsa OK para reintentar.", "Não foi possível acessar seu servidor. Pressione OK para tentar de novo.",
        "Impossible de joindre votre serveur. Appuyez sur OK pour réessayer.", "Dein Server ist nicht erreichbar. Drücke OK, um es erneut zu versuchen.", "Impossibile raggiungere il server. Premi OK per riprovare."],
    ["Another server", "Otro servidor", "Outro servidor", "Un autre serveur", "Anderer Server", "Un altro server"],
    ["Who’s watching?", "¿Quién está viendo?", "Quem está assistindo?",
        "Qui regarde ?", "Wer schaut?", "Chi sta guardando?"],
    ["Someone else", "Otra persona", "Outra pessoa", "Quelqu’un d’autre", "Jemand anderes", "Qualcun altro"],
    ["Quick Connect", "Quick Connect", "Quick Connect", "Quick Connect", "Quick Connect", "Quick Connect"],
    ["Press Back to choose another server.", "Pulsa Atrás para elegir otro servidor.", "Pressione Voltar para escolher outro servidor.",
        "Appuyez sur Retour pour choisir un autre serveur.", "Drücke Zurück, um einen anderen Server zu wählen.", "Premi Indietro per scegliere un altro server."],
    ["Sign in as {}", "Iniciar sesión como {}", "Entrar como {}",
        "Se connecter en tant que {}", "Als {} anmelden", "Accedi come {}"],
    ["USER NAME", "NOMBRE DE USUARIO", "NOME DE USUÁRIO", "NOM D’UTILISATEUR", "BENUTZERNAME", "NOME UTENTE"],
    ["Your user name", "Tu nombre de usuario", "Seu nome de usuário",
        "Votre nom d’utilisateur", "Dein Benutzername", "Il tuo nome utente"],
    ["PASSWORD", "CONTRASEÑA", "SENHA", "MOT DE PASSE", "PASSWORT", "PASSWORD"],
    ["Password", "Contraseña", "Senha", "Mot de passe", "Passwort", "Password"],
    ["Leave the password empty if there isn’t one.", "Deja la contraseña vacía si no tienes.", "Deixe a senha em branco se não houver uma.",
        "Laissez le mot de passe vide s’il n’y en a pas.", "Lass das Passwort leer, wenn es keins gibt.", "Lascia vuota la password se non ce n’è una."],
    ["Type your user name first.", "Primero escribe tu nombre de usuario.", "Digite primeiro seu nome de usuário.",
        "Saisissez d’abord votre nom d’utilisateur.", "Gib zuerst deinen Benutzernamen ein.", "Digita prima il tuo nome utente."],
    ["Signing in…", "Iniciando sesión…", "Entrando…", "Connexion…", "Anmeldung…", "Accesso…"],
    ["That name and password didn’t work.", "Ese nombre y contraseña no funcionaron.", "Esse nome e senha não funcionaram.",
        "Ce nom et ce mot de passe n’ont pas fonctionné.", "Name und Passwort haben nicht gepasst.", "Nome e password non sono corretti."],
    ["1. On your phone or computer, open {} and sign in.", "1. En tu móvil o computadora, abre {} e inicia sesión.", "1. No celular ou computador, abra {} e entre.",
        "1. Sur votre téléphone ou ordinateur, ouvrez {} et connectez-vous.", "1. Öffne {} auf dem Handy oder Computer und melde dich an.", "1. Dal telefono o dal computer, apri {} e accedi."],
    ["2. Go to your profile, then Quick Connect.", "2. Ve a tu perfil y luego a Quick Connect.", "2. Vá ao seu perfil e depois a Quick Connect.",
        "2. Allez dans votre profil, puis Quick Connect.", "2. Geh zu deinem Profil, dann zu Quick Connect.", "2. Vai al tuo profilo, poi su Quick Connect."],
    ["3. Enter this code:", "3. Escribe este código:", "3. Digite este código:",
        "3. Saisissez ce code :", "3. Gib diesen Code ein:", "3. Inserisci questo codice:"],
    ["The screen will move on by itself once you approve it.", "La pantalla avanzará sola en cuanto lo apruebes.", "A tela vai avançar sozinha assim que você aprovar.",
        "L’écran passera à la suite tout seul dès que vous l’aurez approuvé.", "Der Bildschirm geht von selbst weiter, sobald du ihn bestätigt hast.", "La schermata andrà avanti da sola appena lo approvi."],
    ["Press OK to get a new code, or Back to choose again.", "Pulsa OK para pedir otro código o Atrás para volver a elegir.", "Pressione OK para gerar outro código ou Voltar para escolher de novo.",
        "Appuyez sur OK pour un nouveau code, ou sur Retour pour choisir à nouveau.", "Drücke OK für einen neuen Code oder Zurück, um neu zu wählen.", "Premi OK per un nuovo codice o Indietro per scegliere di nuovo."],
    ["Signed in", "Sesión iniciada", "Conectado", "Connecté", "Angemeldet", "Accesso eseguito"],
    ["{} on {}", "{} en {}", "{} em {}", "{} sur {}", "{} auf {}", "{} su {}"],
    ["Exit Kipper?", "¿Salir de Kipper?", "Sair do Kipper?",
        "Quitter Kipper ?", "Kipper beenden?", "Uscire da Kipper?"],
    ["Press Back to sign in with a password instead.", "Pulsa Atrás para iniciar sesión con contraseña.",
        "Pressione Voltar para entrar com senha.", "Appuyez sur Retour pour vous connecter avec un mot de passe.",
        "Drücke Zurück, um dich mit Passwort anzumelden.", "Premi Indietro per accedere con la password."],
    // browsing
    ["Films", "Películas", "Filmes", "Films", "Filme", "Film"],
    ["Favourites", "Favoritos", "Favoritos", "Favoris", "Favoriten", "Preferiti"],
    ["Next up", "A continuación", "A seguir", "À suivre", "Als Nächstes", "Prossimo"],
    ["My libraries", "Mis bibliotecas", "Minhas bibliotecas",
        "Mes bibliothèques", "Meine Bibliotheken", "Le mie librerie"],
    ["Latest in {}", "Lo último en {}", "Novidades em {}", "Nouveautés dans {}", "Neu in {}", "Novità in {}"],
    ["Nothing here yet", "Aún no hay nada aquí", "Nada aqui ainda",
        "Rien ici pour l’instant", "Hier ist noch nichts", "Ancora niente qui"],
    ["Films, series, episodes, albums, artists and songs", "Películas, series, episodios, álbumes, artistas y canciones", "Filmes, séries, episódios, álbuns, artistas e músicas",
        "Films, séries, épisodes, albums, artistes et titres", "Filme, Serien, Folgen, Alben, Künstler und Songs", "Film, serie, episodi, album, artisti e brani"],
    ["A–Z", "A–Z", "A–Z", "A–Z", "A–Z", "A–Z"],
    ["View", "Vista", "Exibição", "Affichage", "Ansicht", "Vista"],
    ["Grid", "Cuadrícula", "Grade", "Grille", "Raster", "Griglia"],
    ["Sections", "Secciones", "Seções", "Sections", "Abschnitte", "Sezioni"],
    ["Pages", "Páginas", "Páginas", "Pages", "Seiten", "Pagine"],
    ["Shelves", "Estantes", "Prateleiras", "Étagères", "Regale", "Scaffali"],
    ["List", "Lista", "Lista", "Liste", "Liste", "Elenco"],
    ["See all", "Ver todo", "Ver tudo", "Tout voir", "Alle ansehen", "Vedi tutto"],
    ["{}–{} of {}", "{}–{} de {}", "{}–{} de {}", "{}–{} sur {}", "{}–{} von {}", "{}–{} di {}"],
    ["turn the page", "cambiar de página", "virar a página", "changer de page", "umblättern", "cambia pagina"],
    ["LIBRARY VIEWS", "VISTAS DE BIBLIOTECA", "EXIBIÇÃO DAS BIBLIOTECAS", "AFFICHAGE DES BIBLIOTHÈQUES", "BIBLIOTHEKSANSICHT", "VISTA DELLE LIBRERIE"],
    ["Recently added", "Añadido recientemente", "Adicionados recentemente",
        "Ajouts récents", "Kürzlich hinzugefügt", "Aggiunti di recente"],
    ["Release date", "Fecha de estreno", "Data de lançamento", "Date de sortie", "Erscheinungsdatum", "Data di uscita"],
    ["Rating", "Calificación", "Avaliação", "Note", "Bewertung", "Valutazione"],
    ["Unwatched", "Sin ver", "Não assistidos", "Non vus", "Ungesehen", "Non visti"],
    ["Albums", "Álbumes", "Álbuns", "Albums", "Alben", "Album"],
    ["Artists", "Artistas", "Artistas", "Artistes", "Künstler", "Artisti"],
    ["Playlists", "Listas", "Playlists", "Playlists", "Playlists", "Playlist"],
    ["{} items", "{} elementos", "{} itens", "{} éléments", "{} Einträge", "{} elementi"],
    ["{} results", "{} resultados", "{} resultados", "{} résultats", "{} Ergebnisse", "{} risultati"],
    ["{} titles", "{} títulos", "{} títulos", "{} titres", "{} Titel", "{} titoli"],
    ["{} title", "{} título", "{} título", "{} titre", "{} Titel", "{} titolo"],
    ["{} tracks", "{} pistas", "{} faixas", "{} pistes", "{} Titel", "{} brani"],
    ["{} h {} min", "{} h {} min", "{} h {} min", "{} h {} min", "{} Std. {} Min.", "{} h {} min"],
    ["on {}", "en {}", "em {}", "sur {}", "auf {}", "su {}"],
    ["Film", "Película", "Filme", "Film", "Film", "Film"],
    ["Collection", "Colección", "Coleção", "Collection", "Sammlung", "Collezione"],
    ["Playlist", "Lista", "Playlist", "Playlist", "Playlist", "Playlist"],
    ["Library", "Biblioteca", "Biblioteca", "Bibliothèque", "Bibliothek", "Libreria"],
    ["FILM", "PELÍCULA", "FILME", "FILM", "FILM", "FILM"],
    ["ALBUM", "ÁLBUM", "ÁLBUM", "ALBUM", "ALBUM", "ALBUM"],
    ["SONG", "CANCIÓN", "MÚSICA", "TITRE", "SONG", "BRANO"],
    ["COLLECTION", "COLECCIÓN", "COLEÇÃO", "COLLECTION", "SAMMLUNG", "COLLEZIONE"],
    ["PLAYLIST", "LISTA", "PLAYLIST", "PLAYLIST", "PLAYLIST", "PLAYLIST"],
    ["LIBRARY", "BIBLIOTECA", "BIBLIOTECA", "BIBLIOTHÈQUE", "BIBLIOTHEK", "LIBRERIA"],
    ["PIN LIBRARIES TO THE TOP BAR", "FIJAR BIBLIOTECAS EN LA BARRA", "FIXAR BIBLIOTECAS NA BARRA", "ÉPINGLER DES BIBLIOTHÈQUES À LA BARRE",
        "BIBLIOTHEKEN IN DER LEISTE ANHEFTEN", "FISSA LE LIBRERIE NELLA BARRA"],
    ["Pinned", "Fijada", "Fixada", "Épinglée", "Angeheftet", "Fissata"],
    ["Not pinned", "Sin fijar", "Não fixada", "Non épinglée", "Nicht angeheftet", "Non fissata"],
    // playing
    ["The demo library has nothing to play.", "La biblioteca de demostración no tiene nada que reproducir.", "A biblioteca de demonstração não tem nada para reproduzir.",
        "La bibliothèque de démo n’a rien à lire.", "Die Demo-Bibliothek hat nichts zum Abspielen.", "La libreria demo non ha nulla da riprodurre."],
    ["Press OK or Back to go back.", "Pulsa OK o Atrás para volver.", "Pressione OK ou Voltar para voltar.", "Appuyez sur OK ou Retour pour revenir.",
        "Drücke OK oder Zurück, um zurückzugehen.", "Premi OK o Indietro per tornare."],
    ["Loading…", "Cargando…", "Carregando…", "Chargement…", "Wird geladen…", "Caricamento…"],
    ["Paused", "En pausa", "Pausado", "En pause", "Pausiert", "In pausa"],
    ["Playing in mpv. Back stops it.", "Reproduciendo en mpv. Atrás lo detiene.", "Reproduzindo no mpv. Voltar para.", "Lecture dans mpv. Retour l’arrête.",
        "Läuft in mpv. Zurück beendet es.", "In riproduzione su mpv. Indietro lo ferma."],
    ["Subtitle style", "Estilo de subtítulos", "Estilo das legendas", "Style des sous-titres", "Untertitelstil", "Stile sottotitoli"],
    ["Original", "Original", "Original", "Originale", "Original", "Originale"],
    ["Quality", "Calidad", "Qualidade", "Qualité", "Qualität", "Qualità"],
    ["Favourite", "Favorito", "Favorito", "Favori", "Favorit", "Preferito"],
    ["Watched", "Visto", "Assistido", "Vu", "Gesehen", "Visto"],
    ["Back 10 s", "Atrás 10 s", "Voltar 10 s", "Reculer de 10 s", "10 s zurück", "Indietro 10 s"],
    ["Play / pause", "Reproducir / pausa", "Reproduzir / pausar", "Lecture / pause", "Wiedergabe / Pause", "Riproduci / pausa"],
    ["Forward 30 s", "Adelante 30 s", "Avançar 30 s", "Avancer de 30 s", "30 s vor", "Avanti 30 s"],
    ["Size · {}", "Tamaño · {}", "Tamanho · {}", "Taille · {}", "Größe · {}", "Dimensione · {}"],
    ["Timing · {}", "Sincronía · {}", "Sincronia · {}", "Décalage · {}", "Timing · {}", "Sincronia · {}"],
    ["Skip intro", "Omitir intro", "Pular abertura", "Passer l’intro", "Intro überspringen", "Salta intro"],
    ["Skip recap", "Omitir resumen", "Pular recapitulação", "Passer le récap", "Rückblick überspringen", "Salta riassunto"],
    ["Skip preview", "Omitir avance", "Pular prévia", "Passer l’aperçu", "Vorschau überspringen", "Salta anteprima"],
    ["Skip credits", "Omitir créditos", "Pular créditos", "Passer le générique", "Abspann überspringen", "Salta titoli di coda"],
    ["Next episode", "Siguiente episodio", "Próximo episódio", "Épisode suivant", "Nächste Folge", "Prossimo episodio"],
    ["UP NEXT", "A CONTINUACIÓN", "A SEGUIR", "À SUIVRE", "ALS NÄCHSTES", "PROSSIMO"],
    ["Starting in {} s · OK to play now · Back to stop", "Empieza en {} s · OK para verlo ya · Atrás para parar",
        "Começa em {} s · OK para ver agora · Voltar para parar", "Début dans {} s · OK pour lancer · Retour pour arrêter",
        "Startet in {} s · OK für sofort · Zurück zum Beenden", "Inizia tra {} s · OK per avviare ora · Indietro per fermare"],
    ["Off", "Desactivados", "Desativadas", "Désactivés", "Aus", "Disattivati"],
    ["Audio", "Audio", "Áudio", "Audio", "Audio", "Audio"],
    ["S{} · E{}", "T{} · E{}", "T{} · E{}", "S{} · É{}", "S{} · F{}", "S{} · E{}"],
    ["All libraries", "Todas las bibliotecas", "Todas as bibliotecas", "Toutes les bibliothèques", "Alle Bibliotheken", "Tutte le librerie"],
    ["All genres", "Todos los géneros", "Todos os gêneros", "Tous les genres", "Alle Genres", "Tutti i generi"],
    ["{} unwatched", "{} sin ver", "{} não assistidos", "{} non vus", "{} ungesehen", "{} non visti"],
    // settings for Jellyfin
    ["After a 10 s countdown", "Tras una cuenta atrás de 10 s", "Após contagem de 10 s", "Après un compte à rebours de 10 s", "Nach 10 s Countdown", "Dopo un conto alla rovescia di 10 s"],
    ["Always", "Siempre", "Sempre", "Toujours", "Immer", "Sempre"],
    ["Any", "Cualquiera", "Qualquer", "Peu importe", "Beliebig", "Qualsiasi"],
    ["Audio language", "Idioma del audio", "Idioma do áudio", "Langue audio", "Audiosprache", "Lingua audio"],
    ["Intros and recaps", "Intros y resúmenes", "Aberturas e recapitulações", "Intros et récaps", "Intros und Rückblicke", "Intro e riassunti"],
    ["Never", "Nunca", "Nunca", "Jamais", "Nie", "Mai"],
    ["OK to play · Back to stop", "OK para ver · Atrás para parar", "OK para ver · Voltar para parar", "OK pour lancer · Retour pour arrêter", "OK zum Abspielen · Zurück zum Beenden", "OK per avviare · Indietro per fermare"],
    ["Only an administrator can refresh libraries.", "Solo un administrador puede actualizar las bibliotecas.", "Só um administrador pode atualizar as bibliotecas.", "Seul un administrateur peut actualiser les bibliothèques.", "Nur Administratoren können Bibliotheken aktualisieren.", "Solo un amministratore può aggiornare le librerie."],
    ["Only forced (signs, songs)", "Solo forzados (carteles, canciones)", "Só forçadas (placas, músicas)", "Forcés seulement (panneaux, chansons)", "Nur erzwungene (Schilder, Lieder)", "Solo forzati (cartelli, canzoni)"],
    ["Open videos fullscreen", "Abrir los vídeos a pantalla completa", "Abrir vídeos em tela cheia", "Ouvrir les vidéos en plein écran", "Videos im Vollbild öffnen", "Apri i video a schermo intero"],
    ["PLAYBACK", "REPRODUCCIÓN", "REPRODUÇÃO", "LECTURE", "WIEDERGABE", "RIPRODUZIONE"],
    ["Copied", "Copiado", "Copiado", "Copié", "Kopiert", "Copiato"],
    ["Refresh libraries", "Actualizar bibliotecas", "Atualizar bibliotecas", "Actualiser les bibliothèques", "Bibliotheken aktualisieren", "Aggiorna librerie"],
    ["SUBTITLES AND AUDIO", "SUBTÍTULOS Y AUDIO", "LEGENDAS E ÁUDIO", "SOUS-TITRES ET AUDIO", "UNTERTITEL UND AUDIO", "SOTTOTITOLI E AUDIO"],
    ["Show a skip button", "Mostrar un botón para omitir", "Mostrar um botão de pular", "Afficher un bouton pour passer", "Überspringen-Taste zeigen", "Mostra un pulsante per saltare"],
    ["Skip them", "Omitirlos", "Pular", "Les passer", "Überspringen", "Saltali"],
    ["Subtitle language", "Idioma de los subtítulos", "Idioma das legendas", "Langue des sous-titres", "Untertitelsprache", "Lingua sottotitoli"],
    ["The demo library has nothing to scan.", "La biblioteca de demostración no tiene nada que analizar.", "A biblioteca de demonstração não tem nada para verificar.", "La bibliothèque de démo n’a rien à analyser.", "Die Demo-Bibliothek hat nichts zu scannen.", "La libreria demo non ha nulla da analizzare."],
    ["Wait for OK", "Esperar a OK", "Esperar OK", "Attendre OK", "Auf OK warten", "Attendi OK"],
    ["When subtitles show", "Cuándo mostrar subtítulos", "Quando mostrar legendas", "Quand afficher les sous-titres", "Wann Untertitel erscheinen", "Quando mostrare i sottotitoli"],
    ["When the audio isn’t my language", "Cuando el audio no está en mi idioma", "Quando o áudio não é no meu idioma", "Quand l’audio n’est pas dans ma langue", "Wenn das Audio nicht meine Sprache ist", "Quando l’audio non è nella mia lingua"],
    ["When the file says", "Cuando lo indique el archivo", "Quando o arquivo indicar", "Quand le fichier le dit", "Wenn die Datei es vorgibt", "Quando lo indica il file"],
    ["Your server is scanning its libraries.", "Tu servidor está analizando sus bibliotecas.", "Seu servidor está verificando as bibliotecas.", "Votre serveur analyse ses bibliothèques.", "Dein Server scannt seine Bibliotheken.", "Il server sta analizzando le librerie."],
    // music
    ["Direct play", "Reproducción directa", "Reprodução direta", "Lecture directe", "Direktwiedergabe", "Riproduzione diretta"],
    ["Direct stream", "Transmisión directa", "Transmissão direta", "Flux direct", "Direktstream", "Streaming diretto"],
    ["Transcoded", "Transcodificado", "Transcodificado", "Transcodé", "Transkodiert", "Transcodificato"],
    ["Play all", "Reproducir todo", "Tocar tudo", "Tout lire", "Alle abspielen", "Riproduci tutto"],
    ["Instant mix", "Mezcla instantánea", "Mix instantâneo", "Mix instantané", "Sofortmix", "Mix istantaneo"],
    ["Lyrics", "Letra", "Letra", "Paroles", "Liedtext", "Testo"],
    ["More by {}", "Más de {}", "Mais de {}", "Plus de {}", "Mehr von {}", "Altro di {}"],
    ["NOW PLAYING", "REPRODUCIENDO", "TOCANDO AGORA", "EN COURS DE LECTURE", "WIRD GESPIELT", "IN RIPRODUZIONE"],
    ["No lyrics for this song.", "Esta canción no tiene letra.", "Esta música não tem letra.", "Pas de paroles pour ce titre.",
        "Kein Liedtext für diesen Song.", "Nessun testo per questo brano."],
    ["Nothing playing", "No se reproduce nada", "Nada tocando", "Rien en cours de lecture", "Es läuft nichts", "Nessuna riproduzione"],
    ["Nothing to mix from here.", "No hay nada para mezclar aquí.", "Nada para misturar aqui.", "Rien à mixer ici.",
        "Hier gibt es nichts zu mixen.", "Niente da mixare qui."],
    ["Queue", "Cola", "Fila", "File d’attente", "Warteschlange", "Coda"],
    // a title's page
    ["HOME ROWS", "FILAS DE INICIO", "LINHAS DO INÍCIO", "RANGÉES DE L’ACCUEIL", "STARTSEITEN-ZEILEN", "RIGHE DELLA HOME"],
    ["Move up", "Subir", "Mover para cima", "Monter", "Nach oben", "Sposta su"],
    ["Move down", "Bajar", "Mover para baixo", "Descendre", "Nach unten", "Sposta giù"],
    ["Add to a playlist", "Añadir a una lista", "Adicionar a uma playlist", "Ajouter à une playlist", "Zu einer Playlist hinzufügen", "Aggiungi a una playlist"],
    ["You have no playlists yet.", "Aún no tienes listas.", "Você ainda não tem playlists.", "Vous n’avez pas encore de playlist.", "Du hast noch keine Playlists.", "Non hai ancora playlist."],
    ["Added to {}", "Añadido a {}", "Adicionado a {}", "Ajouté à {}", "Zu {} hinzugefügt", "Aggiunto a {}"],
    ["Previous episode", "Episodio anterior", "Episódio anterior", "Épisode précédent", "Vorherige Folge", "Episodio precedente"],
    ["About", "Información", "Sobre", "À propos", "Über", "Informazioni"],
    ["SYNOPSIS", "SINOPSIS", "SINOPSE", "SYNOPSIS", "HANDLUNG", "TRAMA"],
    ["FIRST AIRED", "ESTRENO", "ESTREIA", "PREMIÈRE DIFFUSION", "ERSTAUSSTRAHLUNG", "PRIMA TV"],
    ["RELEASED", "ESTRENADA", "LANÇAMENTO", "SORTIE", "ERSCHIENEN", "USCITA"],
    ["LAST AIRED", "ÚLTIMA EMISIÓN", "ÚLTIMA EXIBIÇÃO", "DERNIÈRE DIFFUSION", "ZULETZT AUSGESTRAHLT", "ULTIMA MESSA IN ONDA"],
    ["STATUS", "ESTADO", "SITUAÇÃO", "STATUT", "STATUS", "STATO"],
    ["Continuing", "En emisión", "Em exibição", "En cours", "Laufend", "In corso"],
    ["Ended", "Finalizada", "Encerrada", "Terminée", "Beendet", "Conclusa"],
    ["SEASONS", "TEMPORADAS", "TEMPORADAS", "SAISONS", "STAFFELN", "STAGIONI"],
    ["RUNTIME", "DURACIÓN", "DURAÇÃO", "DURÉE", "LAUFZEIT", "DURATA"],
    ["GENRES", "GÉNEROS", "GÊNEROS", "GENRES", "GENRES", "GENERI"],
    ["STUDIO", "ESTUDIO", "ESTÚDIO", "STUDIO", "STUDIO", "STUDIO"],
    ["ORIGINAL TITLE", "TÍTULO ORIGINAL", "TÍTULO ORIGINAL", "TITRE ORIGINAL", "ORIGINALTITEL", "TITOLO ORIGINALE"],
    ["CAST & CREW", "REPARTO Y EQUIPO", "ELENCO E EQUIPE", "DISTRIBUTION", "BESETZUNG & CREW", "CAST E TROUPE"],
    ["No synopsis for this one.", "Sin sinopsis.", "Sem sinopse.", "Pas de synopsis.", "Keine Handlung hinterlegt.", "Nessuna trama."],
    ["Log file", "Archivo de registro", "Arquivo de log", "Fichier journal", "Protokolldatei", "File di log"],
    ["Printed in the terminal", "Se muestra en el terminal", "Mostrado no terminal", "Affiché dans le terminal", "Im Terminal ausgegeben", "Mostrato nel terminale"],
    ["PERSON", "PERSONA", "PESSOA", "PERSONNE", "PERSON", "PERSONA"],
    ["Cast & crew", "Reparto y equipo", "Elenco e equipe", "Distribution", "Besetzung & Crew", "Cast e troupe"],
    ["Extras", "Extras", "Extras", "Bonus", "Extras", "Extra"],
    ["More like this", "Más títulos similares", "Mais como este", "Dans le même genre", "Mehr davon", "Altri simili"],
    ["Add to favourites", "Añadir a favoritos", "Adicionar aos favoritos",
        "Ajouter aux favoris", "Zu Favoriten hinzufügen", "Aggiungi ai preferiti"],
    ["Remove from favourites", "Quitar de favoritos", "Remover dos favoritos",
        "Retirer des favoris", "Aus Favoriten entfernen", "Rimuovi dai preferiti"],
    ["Mark as unwatched", "Marcar como no visto", "Marcar como não assistido",
        "Marquer comme non vu", "Als ungesehen markieren", "Segna come non visto"],
    ["Marked as unwatched", "Marcado como no visto", "Marcado como não assistido",
        "Marqué comme non vu", "Als ungesehen markiert", "Segnato come non visto"],
    ["Mark season as unwatched", "Marcar temporada como no vista", "Marcar temporada como não assistida",
        "Marquer la saison comme non vue", "Staffel als ungesehen markieren", "Segna la stagione come non vista"],
    ["Shuffle", "Aleatorio", "Aleatório", "Lecture aléatoire", "Zufallswiedergabe", "Riproduzione casuale"],
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use super::*;

    /// Every Rust file under `dir` but this one, with its path.
    fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).expect("the sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("app/i18n.rs") {
                out.push((path.display().to_string(), std::fs::read_to_string(&path).expect("a source")));
            }
        }
    }

    /// The Rust string literal `rest` starts inside of, up to its closing quote.
    fn literal(rest: &str) -> Option<String> {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    'u' => {
                        let hex: String = chars.by_ref().take_while(|c| *c != '}').collect();
                        out.push(char::from_u32(u32::from_str_radix(hex.trim_start_matches('{'), 16).ok()?)?);
                    }
                    _ => return None,
                },
                c => out.push(c),
            }
        }
        None
    }

    /// The keys a source uses: the literal after each `t(`, `tr!(` and `Text::Key(` (`None` for one that can't be
    /// read).
    fn keys_in(source: &str) -> Vec<Option<String>> {
        let mut keys = Vec::new();
        for marker in ["t(\"", "tr!(\"", "Text::Key(\""] {
            let mut from = 0;
            while let Some(at) = source[from..].find(marker) {
                let start = from + at;
                from = start + marker.len();
                // the call itself, not the end of another's name (`print(`, `include_str!(`)
                if source[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                keys.push(literal(&source[from..]));
            }
        }
        keys
    }

    #[test]
    fn every_key_has_its_translations() {
        let mut files = Vec::new();
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut problems = Vec::new();
        let mut used = HashSet::new();
        for (file, source) in &files {
            for key in keys_in(source) {
                let Some(key) = key else {
                    problems.push(format!("{file}: a key that isn't a plain string"));
                    continue;
                };
                let Some(row) = TABLE.get(key.as_str()) else {
                    problems.push(format!("{file}: {key:?} isn't in the table"));
                    continue;
                };
                used.insert(key.clone());
                for (lang, text) in Lang::ALL.iter().zip(row.iter()).skip(1) {
                    if text.trim().is_empty() {
                        problems.push(format!("{key:?} has no {lang:?}"));
                    } else if text.matches("{}").count() != key.matches("{}").count() {
                        problems.push(format!("{key:?} in {lang:?} has other placeholders: {text:?}"));
                    }
                }
            }
        }
        for row in ENTRIES {
            if !used.contains(row[0]) {
                problems.push(format!("{:?} is in the table, but nothing uses it", row[0]));
            }
        }
        assert_eq!(TABLE.len(), ENTRIES.len(), "a key is in the table twice");
        assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    }

    #[test]
    fn the_scan_finds_keys_and_only_keys() {
        let source = "ui.gfx.text(font, 1.0, x, y, t(\"Home\"), c); tr!(\"Season {}\", 2); print(\"no\"); include_str!(\"no\"); \
                      Text::Key(\"a \\\"b\\\"\")";
        let keys: Vec<String> = keys_in(source).into_iter().flatten().collect();
        assert_eq!(keys, ["Home", "Season {}", "a \"b\""]);
    }

    #[test]
    fn placeholders_take_the_values_in_order() {
        assert_eq!(fill("{} · {}", &[&"T1", &5]), "T1 · 5");
        assert_eq!(fill("Rate {}/5", &[&3]), "Rate 3/5");
        assert_eq!(fill("no values", &[]), "no values");
        assert_eq!(translate(Lang::Es, "Season {}"), "Temporada {}");
        assert_eq!(translate(Lang::De, "not a key"), "not a key");
        assert_eq!(translate(Lang::En, "Season {}"), "Season {}");
    }


    #[test]
    fn french_counts_none_as_one() {
        assert!(singular_in(Lang::Fr, 0) && singular_in(Lang::Fr, 1) && !singular_in(Lang::Fr, 2));
        assert!(!singular_in(Lang::Es, 0) && singular_in(Lang::Es, 1) && !singular_in(Lang::En, 2));
    }

    #[test]
    fn dates_go_the_language_s_way() {
        assert_eq!(short_date_in(Lang::Es, 2025, 10, 4), "04/10/25");
        assert_eq!(short_date_in(Lang::En, 2025, 10, 4), "10/04/25");
        assert_eq!(short_date_in(Lang::De, 2025, 10, 4), "04.10.25");
    }
}
