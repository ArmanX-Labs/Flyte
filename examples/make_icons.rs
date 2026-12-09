use std::fs;
use std::path::Path;
use std::process::Command;
use image::{imageops, imageops::FilterType, ImageFormat, Rgba, RgbaImage};

/// Applies a smooth anti-aliased squircle or circular mask (`exp = 2.0` for circle, `4.6` for Apple squircle).
fn apply_shaped_mask(src: &RgbaImage, half_extent_ratio: f64, exp: f64) -> RgbaImage {
    let w = src.width();
    let h = src.height();
    let resized_inner = imageops::resize(src, w, h, FilterType::Lanczos3);
    let mut out = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));

    let cx = (w as f64 - 1.0) / 2.0;
    let cy = (h as f64 - 1.0) / 2.0;
    let half_extent = (w as f64) * half_extent_ratio;
    let edge_width = 1.5 / half_extent;

    for y in 0..h {
        for x in 0..w {
            let nx = ((x as f64) - cx).abs() / half_extent;
            let ny = ((y as f64) - cy).abs() / half_extent;
            let dist = (nx.powf(exp) + ny.powf(exp)).powf(1.0 / exp);

            let alpha_factor = if dist <= 1.0 - edge_width {
                1.0
            } else if dist >= 1.0 + edge_width {
                0.0
            } else {
                1.0 - (dist - (1.0 - edge_width)) / (2.0 * edge_width)
            };

            if alpha_factor > 0.0 {
                let px = resized_inner.get_pixel(x, y);
                let a = ((px[3] as f64) * alpha_factor).round().clamp(0.0, 255.0) as u8;
                out.put_pixel(x, y, Rgba([px[0], px[1], px[2], a]));
            }
        }
    }
    out
}

/// Scales the full-bleed artwork into the Android adaptive icon safe zone while clamping border pixels cleanly.
fn build_android_adaptive_foreground(src: &RgbaImage, size: u32) -> RgbaImage {
    let scaled_size = ((size as f64) * 0.78).round() as u32;
    let inner = imageops::resize(src, scaled_size, scaled_size, FilterType::Lanczos3);
    let margin = (size - scaled_size) / 2;
    let max_inner = scaled_size - 1;
    let mut out = RgbaImage::new(size, size);

    for y in 0..size {
        let sy = y.saturating_sub(margin).min(max_inner);
        for x in 0..size {
            let sx = x.saturating_sub(margin).min(max_inner);
            out.put_pixel(x, y, *inner.get_pixel(sx, sy));
        }
    }
    out
}

/// Renders an obsidian (`#090a0f`) splash screen with the Flyte squircle icon centered.
fn build_splash_image(squircle_icon: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let mut canvas = RgbaImage::from_pixel(w, h, Rgba([9, 10, 15, 255]));
    let icon_size = ((w.min(h) as f64) * 0.24).round().clamp(64.0, 512.0) as u32;
    let icon = imageops::resize(squircle_icon, icon_size, icon_size, FilterType::Lanczos3);
    let ox = ((w - icon_size) / 2) as i64;
    let oy = ((h - icon_size) / 2) as i64;
    imageops::overlay(&mut canvas, &icon, ox, oy);
    canvas
}

fn load_source_icon() -> RgbaImage {
    let primary = "/Users/arman/.gemini/antigravity/brain/95862f38-9b4a-4abb-bbfe-a6afcd369bc4/flyte_app_icon_1796804587167.jpg";
    let fallback = "frontend/ios/App/App/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png";
    let path = if Path::new(primary).exists() { primary } else { fallback };
    image::open(path)
        .expect("Failed to open source icon image")
        .to_rgba8()
}

fn save_resized(img: &RgbaImage, path: &str, w: u32, h: u32) {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let resized = imageops::resize(img, w, h, FilterType::Lanczos3);
    resized.save_with_format(path, ImageFormat::Png).unwrap();
}

fn main() {
    let full_bleed_rgba = load_source_icon();
    let full_1024 = imageops::resize(&full_bleed_rgba, 1024, 1024, FilterType::Lanczos3);

    // 1. Full-bleed icons for iOS App Store, Safari Apple Touch Icon & in-app rounded badges
    full_1024
        .save_with_format(
            "frontend/ios/App/App/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png",
            ImageFormat::Png,
        )
        .unwrap();
    save_resized(&full_1024, "frontend/public/apple-touch-icon.png", 180, 180);
    save_resized(&full_1024, "frontend/public/logo-256.png", 256, 256);

    // 2. macOS squircle mask (~85% tile) for Desktop, Linux, Web favicons & PWA icons
    let squircle_1024 = apply_shaped_mask(&full_1024, 0.425, 4.6);
    let round_1024 = apply_shaped_mask(&full_1024, 0.46, 2.0);
    let android_fg_1024 = build_android_adaptive_foreground(&full_1024, 1024);

    let desktop_web_targets = [
        ("icons/icon.png", 512),
        ("icons/128x128@2x.png", 256),
        ("icons/128x128.png", 128),
        ("icons/32x32.png", 32),
        ("frontend/public/icon-512.png", 512),
        ("frontend/public/icon-192.png", 192),
        ("frontend/public/favicon-32x32.png", 32),
    ];
    for (path, size) in desktop_web_targets {
        save_resized(&squircle_1024, path, size, size);
    }

    // 3. Android mipmap launcher icons (legacy squircle, round, adaptive foreground)
    let android_densities = [
        ("mdpi", 48),
        ("hdpi", 72),
        ("xhdpi", 96),
        ("xxhdpi", 144),
        ("xxxhdpi", 192),
    ];
    for (density, size) in android_densities {
        let base = format!("frontend/android/app/src/main/res/mipmap-{}", density);
        save_resized(&squircle_1024, &format!("{}/ic_launcher.png", base), size, size);
        save_resized(&round_1024, &format!("{}/ic_launcher_round.png", base), size, size);
        save_resized(&android_fg_1024, &format!("{}/ic_launcher_foreground.png", base), size, size);
    }

    // 4. Mobile splash screens (Obsidian #090a0f with centered Flyte icon)
    let android_splashes = [
        ("frontend/android/app/src/main/res/drawable/splash.png", 480, 320),
        ("frontend/android/app/src/main/res/drawable-land-mdpi/splash.png", 480, 320),
        ("frontend/android/app/src/main/res/drawable-land-hdpi/splash.png", 800, 480),
        ("frontend/android/app/src/main/res/drawable-land-xhdpi/splash.png", 1280, 720),
        ("frontend/android/app/src/main/res/drawable-land-xxhdpi/splash.png", 1600, 960),
        ("frontend/android/app/src/main/res/drawable-land-xxxhdpi/splash.png", 1920, 1280),
        ("frontend/android/app/src/main/res/drawable-port-mdpi/splash.png", 320, 480),
        ("frontend/android/app/src/main/res/drawable-port-hdpi/splash.png", 480, 800),
        ("frontend/android/app/src/main/res/drawable-port-xhdpi/splash.png", 720, 1280),
        ("frontend/android/app/src/main/res/drawable-port-xxhdpi/splash.png", 960, 1600),
        ("frontend/android/app/src/main/res/drawable-port-xxxhdpi/splash.png", 1280, 1920),
    ];
    for (path, w, h) in android_splashes {
        let splash = build_splash_image(&squircle_1024, w, h);
        splash.save_with_format(path, ImageFormat::Png).unwrap();
    }

    let ios_splash = build_splash_image(&squircle_1024, 2732, 2732);
    for name in [
        "splash-2732x2732.png",
        "splash-2732x2732-1.png",
        "splash-2732x2732-2.png",
    ] {
        ios_splash
            .save_with_format(
                format!("frontend/ios/App/App/Assets.xcassets/Splash.imageset/{}", name),
                ImageFormat::Png,
            )
            .unwrap();
    }

    // 5. Build macOS iconset -> icons/icon.icns
    let iconset_dir = "icons/icon.iconset";
    fs::create_dir_all(iconset_dir).unwrap();
    let iconset_specs = [
        ("icon_16x16.png", 16),
        ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32),
        ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128),
        ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256),
        ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512),
        ("icon_512x512@2x.png", 1024),
    ];
    for (name, sz) in iconset_specs {
        save_resized(&squircle_1024, &format!("{}/{}", iconset_dir, name), sz, sz);
    }

    let status = Command::new("iconutil")
        .args(["-c", "icns", iconset_dir, "-o", "icons/icon.icns"])
        .status()
        .expect("Failed to run iconutil");
    assert!(status.success(), "iconutil failed");
    let _ = fs::remove_dir_all(iconset_dir);

    // 6. Create Windows ICO
    let ico_sizes = [16u32, 32, 48, 64, 128, 256];
    let mut png_blobs = Vec::new();
    for s in ico_sizes {
        let resized = imageops::resize(&squircle_1024, s, s, FilterType::Lanczos3);
        let mut buf = Vec::new();
        resized
            .write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        png_blobs.push((s, buf));
    }

    let mut ico_data = Vec::new();
    ico_data.extend_from_slice(&0u16.to_le_bytes());
    ico_data.extend_from_slice(&1u16.to_le_bytes());
    ico_data.extend_from_slice(&(ico_sizes.len() as u16).to_le_bytes());

    let mut offset = 6 + (ico_sizes.len() as u32) * 16;
    for (s, blob) in &png_blobs {
        let dim = if *s == 256 { 0u8 } else { *s as u8 };
        ico_data.push(dim);
        ico_data.push(dim);
        ico_data.push(0);
        ico_data.push(0);
        ico_data.extend_from_slice(&1u16.to_le_bytes());
        ico_data.extend_from_slice(&32u16.to_le_bytes());
        ico_data.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        ico_data.extend_from_slice(&offset.to_le_bytes());
        offset += blob.len() as u32;
    }
    for (_, blob) in &png_blobs {
        ico_data.extend_from_slice(blob);
    }

    fs::write("icons/icon.ico", ico_data).unwrap();
    println!("All Web, Android, iOS, and Desktop icons generated successfully!");
}
