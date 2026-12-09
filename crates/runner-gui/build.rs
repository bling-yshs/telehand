//! Renders the icon (the exe's, the window's and the tray's per state), embeds
//! the commit the build is from, and compiles the UI.

use std::{env, fs, path::PathBuf};

const ICON: &str = include_str!("assets/icon.svg");
/// The icon's background colour, swapped for the tray states' colours.
const ICON_COLOR: &str = "#2563EB";

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.svg");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    // The tray icons, one per state, and the window icon, as raw RGBA.
    for (name, color) in [
        ("tray-connected", "#16A34A"),
        ("tray-idle", "#6B7280"),
        ("tray-error", "#DC2626"),
    ] {
        fs::write(
            out.join(format!("{name}.rgba")),
            render(&ICON.replace(ICON_COLOR, color), 32),
        )
        .expect("write tray icon");
    }
    fs::write(out.join("window.rgba"), render(ICON, 64)).expect("write window icon");

    // The exe's icon.
    let mut icon = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 20, 24, 32, 40, 48, 64, 256] {
        let image = ico::IconImage::from_rgba_data(size, size, render(ICON, size));
        icon.add_entry(ico::IconDirEntry::encode(&image).expect("encode icon"));
    }
    let ico_path = out.join("icon.ico");
    icon.write(fs::File::create(&ico_path).expect("create icon.ico"))
        .expect("write icon.ico");
    winresource::WindowsResource::new()
        .set_icon(ico_path.to_str().expect("UTF-8 OUT_DIR"))
        .compile()
        .expect("compile the exe's resources");

    // Builds from GitHub Actions know their commit and branch; the update
    // check compares the commit with the latest build's.
    for (from, to) in [
        ("GITHUB_SHA", "TELEHAND_BUILD_SHA"),
        ("GITHUB_REF_NAME", "TELEHAND_BUILD_BRANCH"),
    ] {
        println!("cargo:rerun-if-env-changed={from}");
        if let Ok(value) = env::var(from) {
            println!("cargo:rustc-env={to}={value}");
        }
    }

    slint_build::compile("ui/app.slint").expect("compile the UI");
}

/// The icon at `size` x `size`, as RGBA.
fn render(svg: &str, size: u32) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("parse the icon");
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("icon size");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.take_demultiplied()
}
