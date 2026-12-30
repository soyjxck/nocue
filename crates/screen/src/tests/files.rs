// SPDX-License-Identifier: GPL-3.0-or-later
//! Writes files in every format the loader reads, good ones and bad ones. Also used by `tests/memory.rs`, so it stands alone.
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use nocue_core::color::Rgb;

/// Red, green and blue side by side, 90 x 30, as lossy WebP. Nothing in Rust writes that yet.
pub const LOSSY_WEBP: &str = "52494646a2000000574542505650382096000000f006009d012a5a001e003eb54ca04b27242321ad4800e016894018f4b81fcaff19b67efaefc805380fe81f8abbdff5a01fd5409b6e737459c05f3f22d432c2a000feecbc9a5daed7f7f05c116dfff9764e8f2d01168d8a107fc2ce63aafda3fec4c3b51ffb47fd8de659e8736fcb7f771648a12ab1d52c4996dfab9cdfc1b9a4cdea5b412454fdc1d6a0007f000446091beba1000000";
/// The same, with only the green part to be seen.
pub const LOSSY_WEBP_WITH_ALPHA: &str = "52494646ce00000057454250565038580a000000100000005900001d0000414c504812000000012093b6897fd3bb6b6044c40488178b0f235650382096000000f006009d012a5a001e003eb54ca04b27242321ad4800e016894018f4b81fcaff19b67efaefc805380fe81f8abbdff5a01fd5409b6e737459c05f3f22d432c2a000feecbc9a5daed7f7f05c116dfff9764e8f2d01168d8a107fc2ce63aafda3fec4c3b51ffb47fd8de659e8736fcb7f771648a12ab1d52c4996dfab9cdfc1b9a4cdea5b412454fdc1d6a0007f000446091beba1000000";
/// 48 x 48: red 255 in the left half, green 255 in the upper half, blue 128 everywhere.
pub const INTERLACED_PNG: &str = "89504e470d0a1a0a0000000d4948445200000030000000300802000001af675e460000007f4944415478daed96410e40110c447b7437f71782452de64791f09259894c9fb694e59c8aac4b5bb254644de2d2b988235317707e532518a078ccf94d9b4f7777324fd74e4b8a904b8cd619b9d24ac5567a04a3754674364618f1426284d163732dee6207bd2200010410400001f4f3df183638a3a63440000104104000757dde0a77c4ce6ae3aa0000000049454e44ae426082";

pub fn from_hex(text: &str) -> Vec<u8> {
    text.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

/// Straight RGBA, drawn pixel by pixel.
pub fn painted(width: usize, height: usize, pixel: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..width * height).flat_map(|i| pixel(i % width, i / width)).collect()
}

pub fn png(rgba: &[u8], width: usize) -> Vec<u8> {
    png_with(rgba, width, png::ColorType::Rgba, |_| {})
}

pub fn png_with(data: &[u8], width: usize, kind: png::ColorType, change: impl FnOnce(&mut png::Info<'_>)) -> Vec<u8> {
    let mut info = png::Info::with_size(width as u32, (data.len() / width / kind.samples()) as u32);
    info.color_type = kind;
    info.bit_depth = png::BitDepth::Eight;
    change(&mut info);
    let mut file = Vec::new();
    png::Encoder::with_info(&mut file, info).unwrap().write_header().unwrap().write_image_data(data).unwrap();
    file
}

pub fn jpeg(rgba: &[u8], width: usize) -> Vec<u8> {
    jpeg_with(rgba, width, |_| {})
}

pub fn jpeg_with(rgba: &[u8], width: usize, change: impl FnOnce(&mut Encoder<&mut Vec<u8>>)) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, 95);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    change(&mut encoder);
    encoder.encode(rgba, width as u16, (rgba.len() / width / 4) as u16, ColorType::Rgba).unwrap();
    file
}

pub fn webp(rgba: &[u8], width: usize) -> Vec<u8> {
    let mut file = Vec::new();
    let height = (rgba.len() / width / 4) as u32;
    image_webp::WebPEncoder::new(&mut file).encode(rgba, width as u32, height, image_webp::ColorType::Rgba8).unwrap();
    file
}

/// Files that promise a picture of this size, with next to nothing behind the promise: PNG, JPEG and WebP.
pub fn heads(width: u16, height: u16) -> [Vec<u8>; 3] {
    let small = painted(16, 16, |_, _| [9, 9, 9, 255]);
    let mut png = Vec::new();
    let mut writer = png::Encoder::new(&mut png, width.into(), height.into()).write_header().unwrap();
    writer.write_chunk(png::chunk::IDAT, &[0]).unwrap();
    drop(writer);
    let mut jpeg = jpeg(&small, 16);
    let at = jpeg.windows(2).position(|mark| mark == [0xFF, 0xC0]).unwrap() + 5;
    jpeg[at..at + 4].copy_from_slice(&[height.to_be_bytes(), width.to_be_bytes()].concat());
    let mut webp = webp(&small, 16);
    assert_eq!((&webp[12..16], webp[20]), (&b"VP8L"[..], 0x2F));
    webp[21..25].copy_from_slice(&(u32::from(width - 1) | u32::from(height - 1) << 14).to_le_bytes());
    [png, jpeg, webp]
}

/// Wraps still WebP pictures of one size in an animated file.
pub fn animated_webp(width: usize, height: usize, frames: &[(Vec<u8>, usize)]) -> Vec<u8> {
    let u24 = |v: usize| (v as u32).to_le_bytes()[..3].to_vec();
    let mut body = b"WEBP".to_vec();
    body.extend(chunk(b"VP8X", &[vec![0x12, 0, 0, 0], u24(width - 1), u24(height - 1)].concat()));
    body.extend(chunk(b"ANIM", &[0; 6]));
    for (webp, milliseconds) in frames {
        let picture: Vec<u8> =
            chunks(webp).into_iter().filter(|c| matches!(&c[..4], b"VP8 " | b"VP8L" | b"ALPH")).flatten().copied().collect();
        body.extend(chunk(b"ANMF", &[vec![0; 6], u24(width - 1), u24(height - 1), u24(*milliseconds), vec![0x02], picture].concat()));
    }
    [b"RIFF".to_vec(), (body.len() as u32).to_le_bytes().to_vec(), body].concat()
}

/// The parts of a WebP file, each with its head.
pub fn chunks(webp: &[u8]) -> Vec<&[u8]> {
    let mut rest = &webp[12..];
    let mut parts = Vec::new();
    while rest.len() >= 8 {
        let length = u32::from_le_bytes(rest[4..8].try_into().unwrap()) as usize;
        let (part, next) = rest.split_at(8 + length + length % 2);
        parts.push(part);
        rest = next;
    }
    parts
}

pub fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = [name.as_slice(), &(data.len() as u32).to_le_bytes(), data].concat();
    chunk.resize(chunk.len() + data.len() % 2, 0);
    chunk
}

/// Writes GIFs with full control over timing, disposal and transparency. Pixels are places in the palette, stored without compression.
#[derive(Clone)]
pub struct Gif(Vec<u8>);

#[derive(Clone, Copy)]
pub struct Frame {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    /// In hundredths of a second.
    pub delay: u16,
    /// 1 keep, 2 clear to background, 3 restore previous.
    pub disposal: u8,
    pub transparent: Option<u8>,
}

impl Frame {
    pub fn all(width: usize, height: usize) -> Self {
        Self { left: 0, top: 0, width, height, delay: 10, disposal: 1, transparent: None }
    }
}

impl Gif {
    pub fn new(width: usize, height: usize, palette: &[Rgb]) -> Self {
        let size = [(width as u16).to_le_bytes(), (height as u16).to_le_bytes()].concat();
        let mut file = [b"GIF89a".as_slice(), &size, &[0xF7, 0, 0]].concat();
        let colors = palette.iter().copied().chain(std::iter::repeat(Rgb::BLACK)).take(256);
        file.extend(colors.flat_map(|c| [c.r, c.g, c.b]));
        file.extend([0x21, 0xFF, 11].iter().chain(b"NETSCAPE2.0").chain(&[3, 1, 0, 0, 0]));
        Self(file)
    }

    pub fn frame(mut self, frame: Frame, pixel: impl Fn(usize, usize) -> u8) -> Self {
        let out = &mut self.0;
        out.extend([0x21, 0xF9, 4, frame.disposal << 2 | u8::from(frame.transparent.is_some())]);
        out.extend(frame.delay.to_le_bytes());
        out.extend([frame.transparent.unwrap_or(0), 0, 0x2C]);
        out.extend([frame.left, frame.top, frame.width, frame.height].iter().flat_map(|v| (*v as u16).to_le_bytes()));
        out.extend([0, 8]);

        let mut data = Vec::new();
        let (mut bits, mut used) = (0u32, 0);
        let mut code = |code: u32, data: &mut Vec<u8>| {
            bits |= code << used;
            used += 9;
            while used >= 8 {
                data.push(bits as u8);
                bits >>= 8;
                used -= 8;
            }
            bits
        };
        for i in 0..frame.width * frame.height {
            if i % 250 == 0 {
                code(256, &mut data); // start the table again before codes would grow to 10 bits
            }
            code(pixel(i % frame.width, i / frame.width).into(), &mut data);
        }
        let rest = code(257, &mut data);
        data.push(rest as u8);
        for block in data.chunks(255) {
            out.push(block.len() as u8);
            out.extend(block);
        }
        out.push(0);
        self
    }

    pub fn fill(self, frame: Frame, color: u8) -> Self {
        self.frame(frame, |_, _| color)
    }

    pub fn file(mut self) -> Vec<u8> {
        self.0.push(0x3B);
        self.0
    }
}

/// A looping plasma: smooth, with a little dither, like the animations people use.
pub fn plasma(frames: usize, delay: u16) -> Vec<u8> {
    let palette: Vec<Rgb> = (0..=255u8).map(|i| hsv(200.0 + f32::from(i) * 0.6, 0.85, 0.25 + f32::from(i) * 0.0029)).collect();
    let mut gif = Gif::new(480, 480, &palette);
    for f in 0..frames {
        let turn = f as f32 / frames as f32 * std::f32::consts::TAU;
        let across: Vec<f32> = (0..480).map(|x| 124.0 + 60.0 * (x as f32 / 47.0 + turn).sin()).collect();
        let down: Vec<f32> = (0..700).map(|y| 60.0 * (y as f32 / 39.0 - turn).cos()).collect();
        gif = gif
            .frame(Frame { delay, ..Frame::all(480, 480) }, |x, y| (across[x] + down[y + x * 2 / 5]) as u8 + ((x * 7 + y * 13) % 5) as u8);
    }
    gif.file()
}

/// A profile like the ones phones put into their pictures: the curve of an ordinary screen, but purer colours.
pub fn wide_profile() -> Vec<u8> {
    profile([[0.515_12, 0.241_2, -0.001_05], [0.291_98, 0.692_25, 0.041_89], [0.157_1, 0.066_57, 0.784_07]])
}

/// What ordinary pictures carry.
pub fn plain_profile() -> Vec<u8> {
    profile([[0.436_07, 0.222_49, 0.013_92], [0.385_15, 0.716_87, 0.097_08], [0.143_07, 0.060_61, 0.714_1]])
}

fn profile(colors: [[f64; 3]; 3]) -> Vec<u8> {
    let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut data: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
    for (name, color) in [b"rXYZ", b"gXYZ", b"bXYZ"].into_iter().zip(colors) {
        data.push((name, [b"XYZ \0\0\0\0".as_slice(), &color.map(fixed).concat()].concat()));
    }
    let curve = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.040_45].map(fixed).concat();
    for name in [b"rTRC", b"gTRC", b"bTRC"] {
        data.push((name, [b"para\0\0\0\0\0\x03\0\0".as_slice(), &curve].concat()));
    }
    let mut icc = vec![0; 128];
    icc[16..24].copy_from_slice(b"RGB XYZ ");
    icc.extend((data.len() as u32).to_be_bytes());
    let mut at = icc.len() + data.len() * 12;
    for (name, content) in &data {
        icc.extend(name.iter());
        icc.extend((at as u32).to_be_bytes());
        icc.extend((content.len() as u32).to_be_bytes());
        at += content.len();
    }
    icc.extend(data.into_iter().flat_map(|(_, content)| content));
    icc
}

pub fn exif(orientation: u8) -> Vec<u8> {
    [b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(), &[orientation, 0, 0, 0, 0, 0, 0]].concat()
}

pub const RED: [u8; 4] = [255, 0, 0, 255];
pub const GREEN: [u8; 4] = [0, 255, 0, 255];
pub const BLUE: [u8; 4] = [0, 0, 255, 255];
pub const COLORS: [Rgb; 6] = [Rgb::new(255, 0, 0), Rgb::new(0, 255, 0), Rgb::new(0, 0, 255), Rgb::WHITE, Rgb::BLACK, Rgb::new(255, 165, 0)];

pub fn hsv(hue: f32, saturation: f32, value: f32) -> Rgb {
    let part = |shift: f32| {
        let k = (shift + hue / 60.0) % 6.0;
        ((value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    Rgb::new(part(5.0), part(3.0), part(1.0))
}

/// Always the same numbers for the same seed.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

/// Red, green and blue side by side, or on top of each other.
pub fn stripes(width: usize, height: usize) -> Vec<u8> {
    painted(width, height, |x, y| [RED, GREEN, BLUE][if width > height { x * 3 / width } else { y * 3 / height }])
}

/// Files of each kind to damage.
pub fn small_files() -> Vec<(&'static str, Vec<u8>)> {
    let picture = stripes(60, 40);
    let one = |left, top, width, height, disposal, transparent| Frame { left, top, width, height, delay: 10, disposal, transparent };
    let gif = Gif::new(20, 20, &COLORS)
        .fill(Frame::all(20, 20), 1)
        .fill(one(5, 5, 10, 10, 3, None), 2)
        .fill(one(8, 8, 12, 12, 2, Some(1)), 3)
        .file();
    let lossy = from_hex(LOSSY_WEBP);
    vec![
        ("png", png_with(&picture, 60, png::ColorType::Rgba, |info| info.icc_profile = Some(wide_profile().into()))),
        ("interlaced png", from_hex(INTERLACED_PNG)),
        ("jpeg", jpeg_with(&picture, 60, |e| e.add_app_segment(1, exif(6)).unwrap())),
        ("progressive jpeg", jpeg_with(&picture, 60, |e| e.set_progressive(true))),
        ("webp", webp(&picture, 60)),
        ("lossy webp", from_hex(LOSSY_WEBP_WITH_ALPHA)),
        ("animated webp", animated_webp(90, 30, &[(lossy.clone(), 50), (webp(&stripes(90, 30), 90), 50), (lossy, 50)])),
        ("gif", gif),
    ]
}

/// Changes a few bytes, cuts pieces out, or cuts the end off.
pub fn damaged(good: &[u8], round: usize, random: &mut Random) -> Vec<u8> {
    let mut bad = good.to_vec();
    for _ in 0..1 + random.below(8) {
        let reach = if random.below(2) == 0 { bad.len().min(120) } else { bad.len() };
        bad[random.below(reach)] = [0xFF, 0, random.next() as u8][random.below(3)];
    }
    if round.is_multiple_of(7) {
        bad.truncate(random.below(bad.len()));
    }
    if round.is_multiple_of(11) && bad.len() > 1 {
        let (a, b) = (random.below(bad.len()), random.below(bad.len()));
        bad.drain(a.min(b)..a.max(b));
    }
    bad
}
