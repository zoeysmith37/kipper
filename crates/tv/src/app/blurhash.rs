//! BlurHash: the few dozen characters Jellyfin sends with each image (`ImageBlurHashes`), decoded into a tiny
//! picture of its colours. Drawn stretched while the real picture loads, so a card shows its colours the moment it's
//! on screen (Speed first: never a spinner). The demo library's `demo:` seeds get a two-tone field instead.

/// Pixels across and down a decoded placeholder: stretched on the GPU, it needs no more.
pub const SIZE: u32 = 24;

const DIGITS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn decode83(text: &str) -> Option<u32> {
    text.chars().try_fold(0u32, |value, c| Some(value * 83 + DIGITS.find(c)? as u32))
}

fn srgb_to_linear(value: u32) -> f32 {
    let v = value as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(value: f32) -> u8 {
    let v = value.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

fn sign_pow(value: f32, exp: f32) -> f32 {
    value.signum() * value.abs().powf(exp)
}

/// A BlurHash as `SIZE`x`SIZE` RGBA pixels, or `None` if it isn't one.
pub fn decode(hash: &str) -> Option<Vec<u8>> {
    if let Some(seed) = hash.strip_prefix("demo:").or_else(|| (!hash.is_ascii() || hash.len() < 6).then_some(hash)) {
        return Some(two_tone(seed));
    }
    let size = decode83(hash.get(0..1)?)?;
    let (nx, ny) = ((size % 9 + 1) as usize, (size / 9 + 1) as usize);
    if hash.len() != 4 + 2 * nx * ny {
        // not a BlurHash: the demo's plain seeds come this way too
        return Some(two_tone(hash));
    }
    let max = (decode83(hash.get(1..2)?)? as f32 + 1.0) / 166.0;
    let mut colors = Vec::with_capacity(nx * ny);
    let dc = decode83(hash.get(2..6)?)?;
    colors.push([srgb_to_linear(dc >> 16), srgb_to_linear((dc >> 8) & 255), srgb_to_linear(dc & 255)]);
    for index in 1..nx * ny {
        let value = decode83(hash.get(4 + index * 2..6 + index * 2)?)?;
        let quant = |v: u32| sign_pow((v as f32 - 9.0) / 9.0, 2.0) * max;
        colors.push([quant(value / (19 * 19)), quant((value / 19) % 19), quant(value % 19)]);
    }
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut pixel = [0.0f32; 3];
            for j in 0..ny {
                for i in 0..nx {
                    let basis = (std::f32::consts::PI * x as f32 * i as f32 / SIZE as f32).cos()
                        * (std::f32::consts::PI * y as f32 * j as f32 / SIZE as f32).cos();
                    let color = colors[i + j * nx];
                    for c in 0..3 {
                        pixel[c] += color[c] * basis;
                    }
                }
            }
            out.extend_from_slice(&[linear_to_srgb(pixel[0]), linear_to_srgb(pixel[1]), linear_to_srgb(pixel[2]), 255]);
        }
    }
    Some(out)
}

/// The demo library's placeholder: its art's two colours, top left to bottom right.
fn two_tone(seed: &str) -> Vec<u8> {
    let (a, b) = kipper_jf::demo::palette(seed);
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let t = (x + y) as f32 / (2 * SIZE - 2) as f32;
            for c in 0..3 {
                out.push((a[c] as f32 * (1.0 - t) + b[c] as f32 * t) as u8);
            }
            out.push(255);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_hash_decodes_to_its_colours() {
        // the BlurHash project's own example
        let pixels = decode("LEHV6nWB2yk8pyo0adR*.7kCMdnj").unwrap();
        assert_eq!(pixels.len(), (SIZE * SIZE * 4) as usize);
        // its average colour is a muted blue-grey; the decoded centre should sit near it
        let centre = &pixels[((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize..][..3];
        assert!(centre.iter().all(|c| (40..=220).contains(c)), "{centre:?}");
    }

    #[test]
    fn anything_else_gets_a_two_tone_field_not_nothing() {
        assert!(decode("a-kitsune").is_some());
        assert_eq!(decode("a-kitsune"), decode("a-kitsune"));
    }
}
