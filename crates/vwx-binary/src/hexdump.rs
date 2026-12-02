//! Classic hex + ASCII dump, 16 bytes per line.

use std::fmt::Write;

pub fn hexdump(bytes: &[u8], base_offset: usize) -> String {
    let mut out = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}  ", base_offset + i * 16);
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => {
                    let _ = write!(out, "{b:02x} ");
                }
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        out.extend(chunk.iter().map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            }
        }));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_line() {
        let s = super::hexdump(b"VectorWorks 2025", 14);
        assert_eq!(
            s,
            "0000000e  56 65 63 74 6f 72 57 6f  72 6b 73 20 32 30 32 35  VectorWorks 2025\n"
        );
    }
}
