// WhatsApp sends opaque pairing data, not a URL. Encode it entirely on-device.
// One QR Model 2 layout suffices for both setup flows: version 15, level L,
// byte mode, mask 0. The four-module white quiet zone is part of the image.
use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, Rgba, RgbaImage};

const SIDE: usize = 77;
const DATA: usize = 523;
const PARITY: usize = 22;
pub(super) const PIXELS: u32 = (SIDE as u32 + 8) * 3;

pub(super) fn render(payload: &str) -> Option<Arc<RenderImage>> {
    let modules = encode(payload.as_bytes())?;
    let pixels = RgbaImage::from_fn(PIXELS, PIXELS, |x, y| {
        let (x, y) = ((x / 3) as usize, (y / 3) as usize);
        let dark =
            (4..SIDE + 4).contains(&x) && (4..SIDE + 4).contains(&y) && modules[y - 4][x - 4];
        let shade = if dark { 0 } else { 255 };
        Rgba([shade, shade, shade, 255])
    });
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

// Reed-Solomon over GF(256) with primitive polynomial x^8+x^4+x^3+x^2+1.
fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = (a << 1) ^ if a & 128 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    product
}

fn codewords(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.is_empty() || payload.len() > DATA - 3 {
        return None;
    }
    // 4-bit mode, 16-bit length, bytes, 4-bit terminator.
    let len = payload.len();
    let mut data = vec![0x40 | (len >> 12) as u8, (len >> 4) as u8];
    let mut carry = (len as u8) << 4;
    for &byte in payload {
        data.push(carry | (byte >> 4));
        carry = byte << 4;
    }
    data.push(carry);
    data.extend([0xec, 0x11].into_iter().cycle().take(DATA - data.len()));

    let mut generator = [0u8; PARITY + 1];
    generator[0] = 1;
    let mut root = 1;
    for degree in 1..=PARITY {
        for i in (1..=degree).rev() {
            generator[i] ^= multiply(generator[i - 1], root);
        }
        root = multiply(root, 2);
    }

    // Five 87-byte blocks and one 88-byte block. Interleave the data
    // columns first, then the equal-length error correction columns.
    let mut parity = [[0u8; PARITY]; 6];
    for (i, remainder) in parity.iter_mut().enumerate() {
        let start = 87 * i;
        for &byte in &data[start..start + 87 + usize::from(i == 5)] {
            let factor = byte ^ remainder[0];
            remainder.copy_within(1.., 0);
            remainder[PARITY - 1] = 0;
            for (digit, coefficient) in remainder.iter_mut().zip(&generator[1..]) {
                *digit ^= multiply(*coefficient, factor);
            }
        }
    }
    let mut out = Vec::with_capacity(DATA + 6 * PARITY);
    for col in 0..87 {
        out.extend(data[col..].iter().step_by(87).take(6));
    }
    out.push(data[DATA - 1]);
    for col in 0..PARITY {
        out.extend(parity.iter().map(|block| block[col]));
    }
    Some(out)
}

fn encode(payload: &[u8]) -> Option<[[bool; SIDE]; SIDE]> {
    let words = codewords(payload)?;
    let mut modules = [[false; SIDE]; SIDE];
    let mut reserved = [[false; SIDE]; SIDE];
    let mut set = |x: usize, y: usize, dark| {
        reserved[y][x] = true;
        modules[y][x] = dark;
    };
    for i in 0..SIDE {
        set(i, 6, i % 2 == 0);
        set(6, i, i % 2 == 0);
    }
    for (cx, cy) in [(3usize, 3usize), (SIDE - 4, 3), (3, SIDE - 4)] {
        for y in cy.saturating_sub(4)..=(cy + 4).min(SIDE - 1) {
            for x in cx.saturating_sub(4)..=(cx + 4).min(SIDE - 1) {
                set(x, y, matches!(x.abs_diff(cx).max(y.abs_diff(cy)), 0 | 1 | 3));
            }
        }
    }
    for y in [6usize, 26, 48, 70] {
        for x in [6usize, 26, 48, 70] {
            if matches!((x, y), (6, 6) | (6, 70) | (70, 6)) {
                continue;
            }
            for j in y - 2..=y + 2 {
                for i in x - 2..=x + 2 {
                    set(i, j, i.abs_diff(x).max(j.abs_diff(y)) != 1);
                }
            }
        }
    }
    // BCH-protected version 15 and format L/0, each written twice.
    for i in 0..18 {
        let bit = 0xf928 & (1 << i) != 0;
        let (x, y) = (SIDE - 11 + i % 3, i / 3);
        set(x, y, bit);
        set(y, x, bit);
    }
    for i in 0..15 {
        let bit = 0x77c4 & (1 << i) != 0;
        let y = match i {
            0..=5 => i,
            6..=7 => i + 1,
            _ => SIDE - 15 + i,
        };
        let x = match i {
            0..=7 => SIDE - 1 - i,
            8 => 7,
            _ => 14 - i,
        };
        set(8, y, bit);
        set(x, 8, bit);
    }
    set(8, SIDE - 8, true);

    // Zigzag from the bottom right, skipping the vertical timing column.
    let mut bits = words.iter().flat_map(|b| (0..8).rev().map(move |i| b & (1 << i) != 0));
    let mut right = SIDE - 1;
    let mut upwards = true;
    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for i in 0..SIDE {
            let y = if upwards { SIDE - 1 - i } else { i };
            for x in [right, right - 1] {
                if !reserved[y][x] {
                    modules[y][x] = bits.next().unwrap_or(false) ^ ((x + y) % 2 == 0);
                }
            }
        }
        upwards = !upwards;
        right = right.saturating_sub(2);
    }
    Some(modules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn byte_mode_matches_reference_matrices() {
        // Python qrcode 7.4.2, version=15, error_correction=L, mask_pattern=0, border=0.
        for (input, digest) in [
            (
                "test-pair".to_owned(),
                "02c35305d6e6e717cd5a07700f14584bc1a87cc8d5bcf8fd7a0b78fb013dc587",
            ),
            ("a".repeat(520), "02042f8d9dce32bbd15662bf64c36c0de95be56f350392d600e016849e7ca43e"),
        ] {
            let modules = encode(input.as_bytes()).unwrap();
            let bytes: Vec<_> = modules.into_iter().flatten().map(u8::from).collect();
            let actual: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(actual, digest);
        }
        assert!(encode(&[0; 521]).is_none());
    }
}
