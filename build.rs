// Встраивает иконку и сведения о версии в voice-mixer.exe.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=docs/icon.ico");
    #[cfg(windows)]
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("windows")
    ) {
        let out_dir = std::env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR");
        let icon_path = std::path::PathBuf::from(out_dir).join("voice-mixer.ico");
        let icon = match std::fs::write(&icon_path, mixer_ico()) {
            // Forward slashes avoid RC treating backslashes as string escapes.
            Ok(()) => icon_path.to_str().map(|path| path.replace('\\', "/")),
            Err(e) => {
                println!("cargo:warning=не удалось создать многомасштабную иконку: {e}");
                None
            }
        };
        let mut res = winresource::WindowsResource::new();
        res.set_icon(icon.as_deref().unwrap_or("docs/icon.ico"));
        res.set("ProductName", "Voice Mixer");
        res.set("FileDescription", "Voice Mixer");
        res.set("OriginalFilename", "voice-mixer.exe");
        let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version is missing");
        let windows_version = format!("{version}.0");
        res.set("FileVersion", &windows_version);
        res.set("ProductVersion", &windows_version);
        if let Err(e) = res.compile() {
            println!("cargo:warning=не удалось встроить иконку в exe: {e}");
        }
    }
}

#[cfg(any(windows, test))]
fn mixer_ico() -> Vec<u8> {
    const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut ico = vec![0, 0, 1, 0]; // ICONDIR, type = icon
    ico.extend_from_slice(&(SIZES.len() as u16).to_le_bytes());
    let mut offset = (6 + SIZES.len() * 16) as u32;
    for size in SIZES {
        let frame_len = 40 + (size * 4 + mask_stride(size)) * size;
        ico.extend_from_slice(&[size as u8, size as u8, 0, 0]); // 0 = 256
        ico.extend_from_slice(&[1, 0, 32, 0]); // one plane, 32 bits per pixel
        ico.extend_from_slice(&frame_len.to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += frame_len;
    }
    ico.reserve(offset as usize - ico.len());
    for size in SIZES {
        ico.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
        ico.extend_from_slice(&size.to_le_bytes());
        ico.extend_from_slice(&(size * 2).to_le_bytes()); // XOR and AND images
        ico.extend_from_slice(&[1, 0, 32, 0]);
        ico.extend_from_slice(&[0; 24]); // BI_RGB; no palette

        let mask_stride = mask_stride(size) as usize;
        let mut mask = vec![0u8; mask_stride * size as usize];
        for (row, y) in (0..size).rev().enumerate() {
            for x in 0..size {
                let pixel = mixer_pixel(size, x, y);
                ico.extend_from_slice(&pixel);
                if pixel[3] == 0 {
                    mask[row * mask_stride + x as usize / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        ico.extend_from_slice(&mask);
    }
    ico
}

#[cfg(any(windows, test))]
fn mask_stride(size: u32) -> u32 {
    ((size + 31) / 32) * 4 // DWORD-aligned 1-bpp rows
}

#[cfg(any(windows, test))]
fn mixer_pixel(size: u32, x: u32, y: u32) -> [u8; 4] {
    // Reproduce the existing window/tray mark, with 4x4 supersampling per pixel.
    let mut cover = 0;
    let mut white = 0;
    for sy in 0..4 {
        for sx in 0..4 {
            let fx = (x as f32 + (sx as f32 + 0.5) / 4.0) * 32.0 / size as f32;
            let dy = (y as f32 + (sy as f32 + 0.5) / 4.0) * 32.0 / size as f32 - 16.0;
            let dx = fx - 16.0;
            if dx * dx + dy * dy < 14.5 * 14.5 {
                cover += 1;
                if ((9.5..13.5).contains(&fx) && dy.abs() < 7.0)
                    || ((14.5..18.5).contains(&fx) && dy.abs() < 11.0)
                    || ((19.5..23.5).contains(&fx) && dy.abs() < 5.0)
                {
                    white += 1;
                }
            }
        }
    }
    if cover == 0 {
        return [0; 4];
    }
    let purple = cover - white;
    [
        255,
        ((92 * purple + 255 * white) / cover) as u8,
        ((124 * purple + 255 * white) / cover) as u8,
        ((255 * cover + 8) / 16) as u8,
    ] // BGRA, straight alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_directory_frames_and_transparency() {
        let ico = mixer_ico();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 10, 0]);
        let u32_at = |at| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap());
        let mut next_frame = 6 + 10 * 16;
        for (i, size) in [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256]
            .into_iter()
            .enumerate()
        {
            let entry = 6 + 16 * i;
            assert_eq!(&ico[entry..entry + 2], &[size as u8, size as u8]);
            let len = u32_at(entry + 8) as usize;
            let frame = u32_at(entry + 12) as usize;
            assert_eq!(frame, next_frame);
            let mask = frame + 40 + (size * size * 4) as usize;
            assert_eq!(frame + len, mask + (mask_stride(size) * size) as usize);
            assert_eq!(u32_at(frame), 40);
            assert_eq!(u32_at(frame + 4), size);
            assert_eq!(u32_at(frame + 8), size * 2);
            assert_eq!(&ico[frame + 40..frame + 44], &[0; 4]);
            assert_ne!(ico[mask] & 0x80, 0);
            let center = frame + 40 + ((size / 2 * size + size / 2) * 4) as usize;
            assert_eq!(&ico[center..center + 4], &[255; 4]);
            next_frame += len;
        }
        assert_eq!(next_frame, ico.len());
    }
}
