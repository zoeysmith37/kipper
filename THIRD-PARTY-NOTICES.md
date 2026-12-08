# Third-party notices

Kipper is MIT-licensed (`LICENSE`). It's forked from Crunchy for webOS by Ian Fernández (MIT), and includes or
builds on the following work, each under its own licence.

| Component | Author | Licence | Where |
|---|---|---|---|
| Crunchy for webOS (renderer, platform layer, controls, look) | Ian Fernández and contributors | MIT | `crates/tv`, `crates/player` |
| [Inter](https://rsms.me/inter/) | Rasmus Andersson | SIL Open Font License 1.1 | `assets/fonts` (`Inter-OFL.txt`) |
| [Noto Sans JP](https://github.com/notofonts/noto-cjk) (TV fallback for CJK text; fetched at build time) | Google / Adobe | SIL Open Font License 1.1 | IPK `assets/fonts/fallback` |
| [libass](https://github.com/libass/libass) 0.17.3 (TV subtitles) | libass contributors | ISC | IPK `lib/libass.so` |
| [FreeType](https://freetype.org) 2.13.3, in libass | The FreeType Project | FreeType License (FTL) | IPK `lib/libass.so` |
| [HarfBuzz](https://github.com/harfbuzz/harfbuzz) 10.1.0, in libass | HarfBuzz contributors | MIT | IPK `lib/libass.so` |
| [FriBidi](https://github.com/fribidi/fribidi) 1.0.16 | FriBidi contributors | LGPL-2.1-or-later, a library of its own (replaceable) | IPK `lib/libfribidi.so.0` |
| [Framework7 Icons](https://github.com/framework7io/framework7-icons) 5.0.5 | Vladimir Kharlampidi | MIT | `assets/icons/open-icons.json` (`LICENSE-framework7-icons.txt`) |
| webOS Wayland protocol definitions from [webosbrew/wayland-protocols](https://github.com/webosbrew/wayland-protocols) | LG Electronics / webosbrew | Apache-2.0 | `crates/tv/protocols` |
| BlurHash decoding, after the [reference algorithm](https://github.com/woltapp/blurhash) | Wolt | MIT | `crates/tv/src/app/blurhash.rs` |
| Rust crates (tokio, reqwest, rustls, glow, fontdue, tiny-skia, image, winit, glutin, wayland-client, khronos-egl, serde, uuid and their dependencies) | their authors | mostly MIT and/or Apache-2.0 | `Cargo.lock` (`cargo tree` lists them) |

"Jellyfin" is a trademark of the Jellyfin project. "LG" and "webOS" are trademarks of LG Electronics. This project
isn't affiliated with, endorsed by or sponsored by either of them.
