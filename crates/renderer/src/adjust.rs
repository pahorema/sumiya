//! Colour adjustments as a fragment shader over the page.
use rune::{ElementShader, ShaderSpec};
use std::cell::OnceCell;
use sumiya_core::{Adjust, Tone};

/// Order of operations: sharpen, levels, gamma, brightness and contrast, saturation,
/// temperature, tone. All in sRGB numbers, the way picture editors label their sliders.
const SOURCE: &str = r#"
fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let here = rune_sample_srgb(in.uv);
    if (here.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    var c = here.rgb;
    let sharpness = rune_param(5u);
    if (sharpness > 0.0) {
        let px = 1.0 / max(u_rune.pixel_size, vec2<f32>(1.0));
        let n = rune_sample_srgb(in.uv + vec2<f32>(0.0, -px.y));
        let s = rune_sample_srgb(in.uv + vec2<f32>(0.0, px.y));
        let w = rune_sample_srgb(in.uv + vec2<f32>(-px.x, 0.0));
        let e = rune_sample_srgb(in.uv + vec2<f32>(px.x, 0.0));
        // Outside the page there is nothing to compare with.
        let nn = select(c, n.rgb, n.a > 0.0);
        let ss = select(c, s.rgb, s.a > 0.0);
        let ww = select(c, w.rgb, w.a > 0.0);
        let ee = select(c, e.rgb, e.a > 0.0);
        let lo = min(c, min(min(nn, ss), min(ww, ee)));
        let hi = max(c, max(max(nn, ss), max(ww, ee)));
        // Contrast adaptive: strong edges are already sharp and get less, and the
        // result stays inside the range of the neighbours, so no halos appear.
        let room = clamp(min(lo, 1.0 - hi) / max(hi, vec3<f32>(0.004)), vec3<f32>(0.0), vec3<f32>(1.0));
        let amount = sqrt(room) * mix(0.0, 0.22, sharpness);
        let sharp = (c - (nn + ss + ww + ee) * amount) / max(1.0 - 4.0 * amount, vec3<f32>(0.1));
        let slack = (hi - lo) * 0.25 * sharpness;
        c = clamp(sharp, lo - slack, hi + slack);
    }
    let black = rune_param(6u);
    let white = rune_param(7u);
    c = clamp((c - black) / max(white - black, 0.05), vec3<f32>(0.0), vec3<f32>(1.0));
    c = pow(c, vec3<f32>(1.0 / rune_param(2u)));
    c = c * (1.0 + rune_param(0u));
    let contrast = rune_param(1u);
    let slope = select(1.0 + contrast, 1.0 + contrast * 2.0, contrast > 0.0);
    c = clamp((c - 0.5) * slope + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
    c = max(mix(vec3<f32>(luma(c)), c, rune_param(3u)), vec3<f32>(0.0));
    let warm = rune_param(4u);
    c = c * vec3<f32>(1.0 + 0.10 * warm, 1.0 + 0.02 * warm, 1.0 - 0.22 * warm);
    let tone = u32(rune_param(8u) + 0.5);
    if (tone == 1u) {
        c = vec3<f32>(
            dot(c, vec3<f32>(0.393, 0.769, 0.189)),
            dot(c, vec3<f32>(0.349, 0.686, 0.168)),
            dot(c, vec3<f32>(0.272, 0.534, 0.131)),
        );
    } else if (tone == 2u) {
        c = 1.0 - c;
    } else if (tone == 3u) {
        c = vec3<f32>(luma(c));
    } else if (tone == 4u) {
        c = c * vec3<f32>(0.78, 0.66, 0.50);
    }
    return rune_from_srgb(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), here.a));
}
"#;

thread_local! {
    static SPEC: OnceCell<ShaderSpec> = const { OnceCell::new() };
}
fn spec() -> ShaderSpec {
    SPEC.with(|cell| cell.get_or_init(|| ShaderSpec::new(SOURCE)).clone())
}

/// The shader for these adjustments, or nothing when they leave the page as it is.
pub fn adjustment(adjust: &Adjust) -> Option<ElementShader> {
    if adjust.is_neutral() {
        return None;
    }
    let a = adjust.checked();
    Some(
        ElementShader::new(spec())
            .uniform_vec4([a.brightness, a.contrast, a.gamma, a.saturation])
            .uniform_vec4([a.temperature, a.sharpness, a.black, a.white])
            .uniform_f32(a.tone.code() as f32),
    )
}

/// What the shader makes of one flat colour, `0xRRGGBB`: for the ground around a page that
/// continues its paper.
pub fn adjusted(rgb: u32, adjust: &Adjust) -> u32 {
    if adjust.is_neutral() {
        return rgb;
    }
    let a = adjust.checked();
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut c = [16, 8, 0].map(|s| (rgb >> s & 255) as f32 / 255.);
    let slope = if a.contrast > 0. {
        1. + a.contrast * 2.
    } else {
        1. + a.contrast
    };
    for v in &mut c {
        *v = ((*v - a.black) / (a.white - a.black).max(0.05)).clamp(0., 1.);
        *v = v.powf(1. / a.gamma) * (1. + a.brightness);
        *v = ((*v - 0.5) * slope + 0.5).clamp(0., 1.);
    }
    let grey = luma(c);
    c = c.map(|v| (grey + (v - grey) * a.saturation).max(0.));
    let warm = a.temperature;
    c = [
        c[0] * (1. + 0.10 * warm),
        c[1] * (1. + 0.02 * warm),
        c[2] * (1. - 0.22 * warm),
    ];
    c = match a.tone {
        Tone::None => c,
        Tone::Sepia => [
            c[0] * 0.393 + c[1] * 0.769 + c[2] * 0.189,
            c[0] * 0.349 + c[1] * 0.686 + c[2] * 0.168,
            c[0] * 0.272 + c[1] * 0.534 + c[2] * 0.131,
        ],
        Tone::Invert => c.map(|v| 1. - v),
        Tone::Grayscale => [luma(c); 3],
        Tone::Night => [c[0] * 0.78, c[1] * 0.66, c[2] * 0.50],
    };
    c.iter().fold(0, |out, v| {
        out << 8 | (v.clamp(0., 1.) * 255.).round() as u32
    })
}

/// Shaders worth compiling before the reader first touches a slider.
pub fn prewarm() -> [ShaderSpec; 1] {
    [spec()]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_needs_no_shader() {
        assert!(adjustment(&Adjust::default()).is_none());
        let sepia = Adjust {
            tone: Tone::Sepia,
            ..Adjust::default()
        };
        let shader = adjustment(&sepia).unwrap();
        let (params, count) = shader.uniform_data().resolve();
        assert_eq!(count, 9);
        assert_eq!((params[0][2], params[1][3], params[2][0]), (1., 1., 1.));
    }
    #[test]
    fn a_flat_colour_follows_the_page() {
        let look = |edit: fn(&mut Adjust)| {
            let mut a = Adjust::default();
            edit(&mut a);
            adjusted(0xfaf8f0, &a)
        };
        assert_eq!(look(|_| {}), 0xfaf8f0);
        assert_eq!(look(|a| a.tone = Tone::Invert), 0x05070f);
        assert_eq!(look(|a| a.brightness = -1.), 0);
        let grey = look(|a| a.saturation = 0.);
        assert!(grey >> 16 == grey & 255);
        let warm = look(|a| a.temperature = 1.);
        assert!(warm & 255 < 0xc0 && warm >> 16 == 0xff);
    }
}
