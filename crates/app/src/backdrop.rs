// SPDX-License-Identifier: GPL-3.0-or-later
//! Light behind the hardware. A repeatable grain keeps soft gradients from showing bands on an 8-bit display.

use nocue_window::{Color, Image, Rgb8Pixel, SharedPixelBuffer};

/// How far the light reaches from its middle, by the size of the window, and at least how far down.
const REACH: f32 = 0.8;
const LEAST_DOWN: f32 = 500.0;
/// It begins this far down, so that the top of the window is of one piece with its title bar.
const BEGINS: f32 = 110.0;
/// One pixel stands for this many of the screen in each direction. Nobody can see the difference, and it takes a quarter of the memory.
const COARSE: f32 = 2.0;
const SHADES: usize = 1024;

/// All sizes are logical pixels of the window.
#[derive(Clone, Copy)]
pub struct Light {
    /// Glass uses a wash of colour, dark or light. Classic uses the overhead lamp.
    pub glass: Option<bool>,
    pub size: (f32, f32),
    pub middle: (f32, f32),
    pub scale: f32,
    pub back: Color,
    /// What the back looks like in the middle of the light.
    pub lit: Color,
}

/// From 0 to 1 without a corner at either end.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub fn draw(light: &Light) -> Image {
    if let Some(dark) = light.glass {
        return glass(light.back, dark);
    }
    let one = COARSE / light.scale.max(0.1);
    let count = |length: f32| (length / one).ceil().clamp(1.0, 8192.0) as u32;
    let (width, height) = (count(light.size.0), count(light.size.1));
    // How bright it is, by the square of the distance from the middle.
    let shades: Vec<u32> = (0..SHADES)
        .map(|i| {
            let far = (i as f32 / SHADES as f32).sqrt();
            ((1.0 - smooth(far)).powf(1.2) * 256.0) as u32
        })
        .collect();
    let distance = |i: u32, middle: f32, reach: f32| ((i as f32 + 0.5) * one - middle).powi(2) / (reach * reach) * SHADES as f32;
    let across: Vec<f32> = (0..width).map(|x| distance(x, light.middle.0, light.size.0 * REACH)).collect();
    let (back, lit) = (light.back, light.lit);
    let parts =
        [(back.red(), lit.red()), (back.green(), lit.green()), (back.blue(), lit.blue())].map(|(a, b)| (u32::from(a), u32::from(b)));

    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    // The same grain every time: xorshift with a fixed seed.
    let mut chance = 0x9E37_79B9_u32;
    for (y, line) in buffer.make_mut_slice().chunks_exact_mut(width as usize).enumerate() {
        let down = distance(y as u32, light.middle.1, (light.size.1 * REACH).max(LEAST_DOWN));
        let begun = (smooth(y as f32 * one / BEGINS) * 256.0) as u32;
        for (pixel, across) in line.iter_mut().zip(&across) {
            let grain = dither(&mut chance);
            let shade = shades.get((across + down) as usize).map_or(0, |shade| (shade * begun) >> 8);
            // The same chance for all three, so that no pixel gets a colour.
            let [r, g, b] = parts.map(|(back, lit)| ((back * (256 - shade) + lit * shade + grain) >> 8) as u8);
            *pixel = Rgb8Pixel::new(r, g, b);
        }
    }
    Image::from_rgb8(buffer)
}

fn dither(chance: &mut u32) -> u32 {
    *chance ^= *chance << 13;
    *chance ^= *chance >> 17;
    *chance ^= *chance << 5;
    *chance >> 24
}

/// These broad reflections have no sharp detail. Stretch one small texture across
/// the window so resizing, scrolling and live temperature updates need no new pixels.
fn glass(back: Color, dark: bool) -> Image {
    const WIDTH: u32 = 480;
    const HEIGHT: u32 = 300;
    // Centres and radii in percent of the window, followed by dark and light tints.
    // The upper band picks up the hardware colours. Leave the readings quieter,
    // then bring the colour back under the floating profile selector.
    let reflections = [
        (33., 33., 12., 12., 0x211f54, 0xe7e3fa),
        (36., 17., 9., 10., 0x42203e, 0xfddfeb),
        (48., 21., 11., 13., 0x172440, 0xdee9fc),
        (67., 25., 13., 16., 0x331736, 0xf5edf6),
        (80., 16., 9., 10., 0x3c1633, 0xeee4fa),
        (85., 33., 9., 8., 0x1a2340, 0xe0edfd),
        (51., 48., 23., 31., 0x19182f, 0xdef4ff),
        (69., 69., 24., 18., 0x15152a, 0xe6e5fb),
        (28., 86., 8., 10., 0x2b295e, 0xe2defa),
        (34., 96., 12., 9., 0x11274b, 0xc9edf9),
        (51., 91., 11., 11., 0x531835, 0xe4cbef),
        (66., 95., 12., 13., 0x211c4b, 0xd8d7f5),
        (88., 90., 12., 9., 0x481931, 0xfbd6e9),
        (98., 97., 7., 12., 0x101017, 0xc8effa),
    ];
    // A two-dimensional Gaussian is the product of its horizontal and vertical
    // profiles. Evaluate the exponential only once per column and once per row.
    let falloff = |at: f32, center: f32, radius: f32| (-((at - center) / radius).powi(2)).exp();
    let rgb = |c: Color| [c.red(), c.green(), c.blue()].map(f32::from);
    let base = rgb(back);
    let lights = reflections.map(|(x, y, rx, ry, night, day)| {
        let tint = rgb(Color::hex(if dark { night } else { day }));
        let delta = [tint[0] - base[0], tint[1] - base[1], tint[2] - base[2]];
        let across: Vec<_> = (0..WIDTH).map(|i| falloff(i as f32 * 100. / WIDTH as f32, x, rx)).collect();
        (y, ry, delta, across)
    });
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(WIDTH, HEIGHT);
    let mut chance = 0x9E37_79B9_u32;
    let mut row = vec![base; WIDTH as usize];
    for (i, line) in buffer.make_mut_slice().as_chunks_mut::<{ WIDTH as usize }>().0.iter_mut().enumerate() {
        let y = i as f32 * 100. / HEIGHT as f32;
        let fade = smooth(y / 9.); // Match the title bar along the top edge.
        row.fill(base);
        for (center, radius, [r, g, b], across) in &lights {
            let down = falloff(y, *center, *radius) * fade;
            if down < 0.001 {
                continue;
            }
            for (pixel, x) in row.iter_mut().zip(across) {
                let intensity = down * x;
                pixel[0] += r * intensity;
                pixel[1] += g * intensity;
                pixel[2] += b * intensity;
            }
        }
        for (pixel, channels) in line.iter_mut().zip(&row) {
            let grain = dither(&mut chance) as f32 / 256.;
            let [r, g, b] = channels.map(|channel| (channel + grain) as u8);
            *pixel = Rgb8Pixel::new(r, g, b);
        }
    }
    Image::from_rgb8(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_keeps_the_title_bar_plain_and_puts_colour_under_the_controls() {
        // Secondary labels can sit directly over the artwork at smaller window sizes.
        let linear: [f32; 256] = std::array::from_fn(|i| {
            let v = i as f32 / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        let luminance = |r: u8, g: u8, b: u8| 0.2126 * linear[r as usize] + 0.7152 * linear[g as usize] + 0.0722 * linear[b as usize];
        for dark in [true, false] {
            let back = Color::hex(if dark { 0x101017 } else { 0xf5f6fb });
            let light = Light { glass: Some(dark), size: (920., 650.), middle: (460., 180.), scale: 1., back, lit: back };
            let pixels = draw(&light).to_rgb8().expect("RGB backdrop");
            let image = pixels.as_slice();
            let width = pixels.width() as usize;
            let height = pixels.height() as usize;
            assert!(image[..width].iter().all(|p| *p == Rgb8Pixel::new(back.red(), back.green(), back.blue())));
            let sample = |x: usize| image[height * 90 / 100 * width + width * x / 100];
            let blue = sample(31);
            let rose = sample(88);
            assert!(blue.b > blue.r && rose.r > rose.g, "profile bar picks up two different colours");
            let label = Color::hex(if dark { 0xb6babf } else { 0x4a4e54 });
            let text = luminance(label.red(), label.green(), label.blue());
            for p in image {
                let bg = luminance(p.r, p.g, p.b);
                let (lighter, darker) = if dark { (text, bg) } else { (bg, text) };
                assert!((lighter + 0.05) / (darker + 0.05) >= 4.5, "poor contrast on {p:?}");
            }
            let resized = draw(&Light { size: (3840., 2160.), scale: 2., ..light }).to_rgb8().expect("RGB backdrop");
            assert!(image == resized.as_slice(), "glass texture can be reused at a new size and DPI");
        }
    }

    #[test]
    fn light_falls_on_its_middle_and_fades_without_steps() {
        let (back, lit) = (Color::from_rgb_u8(11, 12, 14), Color::from_rgb_u8(44, 45, 47));
        let light = Light { glass: None, size: (900.0, 600.0), middle: (450.0, 160.0), scale: 1.0, back, lit };
        let image = draw(&light);
        let pixels = image.to_rgb8().expect("made from pixels");
        assert_eq!((pixels.width(), pixels.height()), (450, 300));
        // The mean of a small field, because single pixels are left to chance.
        let mean = |x: usize, y: usize| {
            let field = (0..12).flat_map(|dy| (0..12).map(move |dx| (y + dy) * 450 + x + dx));
            field.map(|i| f32::from(pixels.as_slice()[i].r)).sum::<f32>() / 144.0
        };
        assert!((mean(219, 74) - 44.0).abs() < 0.6 && mean(0, 280) < 14.0);
        assert!(pixels.as_slice()[..450].iter().all(|p| p.r == 11), "one piece with the title bar");
        let way: Vec<f32> = (0..20).map(|i| mean(225 + i * 8, 74)).collect();
        assert!(way.windows(2).all(|two| two[1] < two[0] + 0.2 && two[0] - two[1] < 2.6), "{way:?}");
        // Whatever the size is for a moment.
        draw(&Light { size: (0.0, 0.0), ..light });
        draw(&Light { size: (700.0, 0.5), scale: 0.0, ..light });
    }
}
