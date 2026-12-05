//! Writes the icon files under `assets/`: `cargo run -p trailmix-icon --example gen`.
use trailmix_theme::Theme;

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    std::fs::create_dir_all(&dir).unwrap();
    let dark = Theme::dark();
    std::fs::write(
        dir.join("icon.svg"),
        trailmix_icon::svg(&trailmix_icon::Palette::of(&dark)),
    )
    .unwrap();
    std::fs::write(dir.join("icon.png"), trailmix_icon::icon_png(&dark, 256)).unwrap();
    std::fs::write(
        dir.join("icon.ico"),
        trailmix_icon::ico(&dark, &[16, 32, 48, 64, 128, 256]),
    )
    .unwrap();
    println!("wrote {}", dir.display());
}
