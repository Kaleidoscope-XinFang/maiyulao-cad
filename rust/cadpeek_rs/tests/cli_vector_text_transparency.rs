#![cfg(feature = "cli")]
//! Verify the paint actually used by visible glyphs, underline strokes and the SHX search layer.

use acadrust::entities::{MText, Text};
use acadrust::tables::{Layer, TextStyle};
use acadrust::{types::Transparency, CadDocument, DxfWriter, EntityType, Vector3};
use std::path::Path;

pub mod support;
use support::{hermetic_cmd, hermetic_tempdir, path_str};

fn render(dir: &Path, doc: &CadDocument, format: &str) -> std::path::PathBuf {
    let source = dir.join("input.dxf");
    let output = dir.join(format!("result.{format}"));
    DxfWriter::new(doc).write_to_file(&source).unwrap();
    let result = hermetic_cmd()
        .current_dir(dir)
        .args([
            "render",
            path_str(&source),
            "--layout",
            "Model",
            "-o",
            path_str(&output),
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    output
}

#[derive(Default, Debug)]
struct Paints {
    text: Vec<u8>,
    strokes: Vec<u8>,
    hidden_text: bool,
}

// Follow the active graphics state. A resource dictionary alone doesn't prove
// that the exporter used an opacity on a text run or restored it afterwards.
fn pdf_paints(path: &Path) -> Paints {
    let pdf = lopdf::Document::load(path).unwrap();
    let page = pdf.get_pages()[&1];
    let resources = pdf
        .get_dictionary(page)
        .unwrap()
        .get_deref(b"Resources", &pdf)
        .unwrap()
        .as_dict()
        .unwrap();
    let mut paints = Paints::default();
    let mut stack = Vec::new();
    let (mut fill, mut stroke, mut hidden) = (255, 255, false);
    for op in pdf.get_and_decode_page_content(page).unwrap().operations {
        match op.operator.as_str() {
            "q" => stack.push((fill, stroke, hidden)),
            "Q" => (fill, stroke, hidden) = stack.pop().unwrap(),
            "gs" => {
                let name = op.operands[0].as_name().unwrap();
                let state = resources
                    .get_deref(b"ExtGState", &pdf)
                    .unwrap()
                    .as_dict()
                    .unwrap()
                    .get_deref(name, &pdf)
                    .unwrap()
                    .as_dict()
                    .unwrap();
                for (key, channel) in [(b"ca", &mut fill), (b"CA", &mut stroke)] {
                    if let Ok(value) = state.get(key) {
                        *channel = (value.as_float().unwrap() * 255.0).round() as u8;
                    }
                }
            }
            "Tr" => hidden = op.operands[0].as_i64().unwrap() == 3,
            "Tj" | "TJ" if hidden => paints.hidden_text = true,
            "Tj" | "TJ" => paints.text.push(fill),
            "S" => paints.strokes.push(stroke),
            _ => {}
        }
    }
    paints
}

#[test]
fn text_inherits_layer_opacity_and_explicit_opacity_wins_in_both_formats() {
    let tmp = hermetic_tempdir();
    let mut doc = CadDocument::new();
    let mut layer = Layer::new("FADED");
    layer.transparency = Transparency::from_percent_points(50.0);
    doc.layers.add(layer).unwrap();
    let mut style = TextStyle::new("PLAIN");
    style.font_file = "sans.ttf".into();
    doc.text_styles.add(style).unwrap();
    for (value, y, tr) in [
        ("%%uFAINT%%u", 10.0, Transparency::ByLayer),
        ("SOLID", 50.0, Transparency::OPAQUE),
    ] {
        let mut text = Text::with_value(value, Vector3::new(2., y, 0.)).with_height(8.);
        text.style = "PLAIN".into();
        text.common.layer = "FADED".into();
        text.common.transparency = tr;
        doc.add_entity(EntityType::Text(text)).unwrap();
    }
    let mut m = MText::with_value("TINT", Vector3::new(2., 30., 0.)).with_height(8.);
    m.style = "PLAIN".into();
    m.common.transparency = Transparency::from_percent_points(75.);
    doc.add_entity(EntityType::MText(Box::new(m))).unwrap();

    let svg = std::fs::read_to_string(render(tmp.path(), &doc, "svg")).unwrap();
    let tag = |label: &str| {
        svg.lines()
            .find(|line| line.contains(&format!(">{label}</text>")))
            .unwrap()
    };
    assert!(tag("FAINT").contains("text-decoration=\"underline\""));
    assert!(tag("FAINT").contains("fill-opacity=\"0.498\""));
    assert!(tag("TINT").contains("fill-opacity=\"0.247\""));
    assert!(!tag("SOLID").contains("opacity"));

    let pdf = pdf_paints(&render(tmp.path(), &doc, "pdf"));
    assert_eq!(pdf.text, [127, 255, 63], "{pdf:?}");
    assert_eq!(pdf.strokes, [127], "underline: {pdf:?}");
}

#[test]
fn shx_strokes_take_the_text_opacity_and_the_search_overlay_stays_invisible() {
    let tmp = hermetic_tempdir();
    std::fs::write(
        tmp.path().join("simplex.shx"),
        acadrust::render::acadrust_shx(),
    )
    .unwrap();
    let mut doc = CadDocument::new();
    let mut style = TextStyle::new("STROKE");
    style.font_file = "simplex.shx".into();
    doc.text_styles.add(style).unwrap();
    let mut text = Text::with_value("ABC", Vector3::new(2., 10., 0.)).with_height(8.);
    text.style = "STROKE".into();
    text.common.transparency = Transparency::from_percent_points(20.);
    doc.add_entity(EntityType::Text(text)).unwrap();
    let pdf = pdf_paints(&render(tmp.path(), &doc, "pdf"));
    assert_eq!(pdf.strokes, [204], "{pdf:?}");
    assert!(pdf.hidden_text && pdf.text.is_empty(), "{pdf:?}");
}
