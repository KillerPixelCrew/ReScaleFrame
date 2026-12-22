// SPDX-License-Identifier: MIT
//! PNG files with stored (not packed) data.
use std::io::Write;
use std::path::Path;

fn crc(bytes: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes.iter().copied().flatten() {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = crc >> 1 ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
        }
    }
    !crc
}

pub fn write(path: &Path, [width, height]: [u32; 2], rgb: &[u8]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity(rgb.len() + height as usize);
    for row in rgb.chunks_exact(width as usize * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut data = vec![0x78, 0x01];
    let last = raw.len().div_ceil(65535) - 1;
    for (index, part) in raw.chunks(65535).enumerate() {
        data.push(u8::from(index == last));
        data.extend((part.len() as u16).to_le_bytes());
        data.extend((!(part.len() as u16)).to_le_bytes());
        data.extend_from_slice(part);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    data.extend((b << 16 | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    file.write_all(b"\x89PNG\r\n\x1a\n")?;
    for (kind, body) in [
        (b"IHDR", &header[..]),
        (b"IDAT", &data[..]),
        (b"IEND", &[][..]),
    ] {
        file.write_all(&(body.len() as u32).to_be_bytes())?;
        file.write_all(kind)?;
        file.write_all(body)?;
        file.write_all(&crc(&[kind, body]).to_be_bytes())?;
    }
    file.flush()
}
