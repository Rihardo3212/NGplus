//! Draws the app icon (`assets/logo.svg`) at the sizes Windows uses and
//! writes `assets/ngplus.ico`. Run it after changing the logo.
//!
//! ```text
//! cargo run -p ngplus --example make_icon
//! ```

use anyhow::Context;
use image::ExtendedColorType;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use resvg::{tiny_skia, usvg};

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// The logo as straight-alpha RGBA, `size` pixels square.
fn render(tree: &usvg::Tree, size: u32) -> anyhow::Result<Vec<u8>> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("icon size is zero")?;
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia keeps premultiplied colours; an icon wants them straight.
    Ok(pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect())
}

fn main() -> anyhow::Result<()> {
    let svg = std::fs::read("assets/logo.svg").context("run this from the repository root")?;
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default())?;
    let frames = SIZES
        .iter()
        .map(|&s| {
            Ok(IcoFrame::as_png(
                &render(&tree, s)?,
                s,
                s,
                ExtendedColorType::Rgba8,
            )?)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let file = std::fs::File::create("assets/ngplus.ico")?;
    IcoEncoder::new(file).encode_images(&frames)?;
    println!("wrote assets/ngplus.ico");
    Ok(())
}
