use crate::*;
use remex_config::{Map, Settings, Value, json};
use remex_syntax::ScopeStack;

fn hex(text: &str) -> String {
    Color::parse(text).unwrap_or_else(|| panic!("{text}")).to_hex()
}

#[test]
fn color_expressions() {
    for (text, want) in [
        ("#abc", "#aabbcc"),
        ("#11223380", "#11223380"),
        ("RebeccaPurple", "#663399"),
        ("rgb(255, 0, 50%)", "#ff0080"),
        ("hsl(210, 50%, 60%)", "#6699cc"),
        ("hsla(0, 100%, 50%, 0.5)", "#ff000080"),
        ("hwb(120, 0%, 0%)", "#00ff00"),
        ("color(white a(0.5) a(* 0.5))", "#ffffff40"),
        ("color(black blend(white 75%))", "#404040"),
        ("color(hsl(0, 100%, 50%) l(- 25%))", "#800000"),
        ("color(red alpha(40%))", "#ff000066"),
    ] {
        assert_eq!(hex(text), want, "{text}");
    }
    for bad in ["", "nope", "#12", "var(x)", "color(red what(1))", "hsl(1)"] {
        assert_eq!(Color::parse(bad), None, "{bad}");
    }
    let c = Color::parse("color(#777 min-contrast(#777 4.5))").unwrap();
    assert!(c.contrast(Color::parse("#777").unwrap()) >= 4.49);
    let mut vars = Vars::new();
    vars.insert("a".into(), "var(b)".into());
    vars.insert("b".into(), "var(a)".into());
    assert_eq!(Color::eval("var(a)", &vars), None);
}

fn scheme(text: &str) -> ColorScheme {
    ColorScheme::from_value(&json::parse(text).unwrap(), "Packages/X/My.sublime-color-scheme")
}

#[test]
fn scheme_rules() {
    let s = scheme(
        r##"{"variables": {"r": "#f00"}, "globals": {"background": "#222", "foreground": "#ddd", "brackets_options": "underline"},
        "rules": [
          {"scope": "string", "foreground": "var(r)", "font_style": "italic"},
          {"scope": "string.quoted", "foreground": "#0f0"},
          {"scope": "string", "foreground": "#00f"},
          {"scope": "invalid", "background": "#fff", "foreground_adjust": "l(- 50%)"},
          {"scope": "source.semantic", "foreground": ["#111", "#222"]}]}"##,
    );
    let style = |scopes: &str| s.style(ScopeStack::parse(scopes));
    assert_eq!(s.name, "My");
    assert!(s.is_dark());
    assert_eq!(s.option("brackets_options"), Some("underline"));
    assert_eq!(style("source.x").fg.to_hex(), "#dddddd");
    let quoted = style("source.x string.quoted.double");
    assert_eq!((quoted.fg.to_hex().as_str(), quoted.italic), ("#00ff00", true));
    assert_eq!(style("source.x string.other").fg.to_hex(), "#0000ff");
    assert_eq!(style("invalid").fg.to_hex(), "#5e5e5e");
    assert_eq!(style("source.semantic").hashed.len(), 2);
    assert_eq!(Color::eval("var(--redish)", s.vars()).unwrap().to_hex(), "#ff0000");
}

#[test]
fn theme_rules() {
    let v = json::parse(
        r##"{"variables": {"bg": "#102030", "o": {"target": 0.5, "speed": 4.0, "interpolation": "smoothstep"}},
        "rules": [
          {"class": "tab_control", "layer0.tint": "var(bg)", "layer0.opacity": 1.0, "content_margin": [1, 2]},
          {"class": "tab_control", "attributes": ["selected", "!hover"], "layer0.tint": [255, 0, 0], "layer0.opacity": "var(o)"},
          {"class": "label", "fg": "color(var(bg) a(0.5))"},
          {"class": "label", "parents": [{"class": "window", "attributes": ["file_dark"]}, {"class": "tab_control"}], "fg": "white"},
          {"class": "label", "settings": ["big"], "font.size": 20},
          {"class": "label", "settings": {"style": ["", "a"]}, "font.bold": true},
          {"class": "label", "platforms": ["beos"], "fg": "red"}]}"##,
    )
    .unwrap();
    let theme = Theme::from_value("T", v, &Settings::new(vec![Map::new().into()]), &Vars::new());
    let node = |class, attrs| Node { class, attrs };
    let (win, none) = (node("window", Attrs::FILE_DARK), Attrs::default());
    let tab = theme.props(&[win, node("tab_control", none)]);
    assert_eq!(tab.margin("content_margin"), [1.0, 2.0, 1.0, 2.0]);
    assert_eq!(tab.layers[0].tint.unwrap().to_hex(), "#102030");
    let on = theme.props(&[win, node("tab_control", Attrs::SELECTED)]);
    assert_eq!(on.layers[0].tint.unwrap().to_hex(), "#ff0000");
    assert_eq!(on.layers[0].opacity, Tween { target: 0.5, speed: 4.0, smooth: true });
    let hover = theme.props(&[win, node("tab_control", Attrs(Attrs::SELECTED.0 | Attrs::HOVER.0))]);
    assert_eq!(hover.layers[0].tint, tab.layers[0].tint);

    let inside = theme.props(&[win, node("tab_control other", none), node("box", none), node("label", none)]);
    assert_eq!(inside.color("fg"), Some(Color::WHITE));
    assert_eq!((inside.num("font.size"), inside.bool("font.bold", false)), (None, true));
    let outside = theme.props(&[node("window", none), node("tab_control", none), node("label", none)]);
    assert_eq!(outside.color("fg").unwrap().to_hex(), "#10203080");
    assert_eq!(outside.get("x"), None::<&Value>);
}

#[test]
fn png() {
    // 2x2: red, green / blue, half transparent white; second row uses "up".
    let raw = [0, 255, 0, 0, 255, 0, 255, 0, 255, 2, 1, 0, 255, 0, 255, 0, 255, 129];
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], body: &[u8]| {
        file.extend((body.len() as u32).to_be_bytes());
        file.extend(kind);
        file.extend(body);
        file.extend([0; 4]);
    };
    chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
    chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    chunk(b"IEND", &[]);
    let img = decode_png(&file).unwrap();
    assert_eq!((img.width, img.height), (2, 2));
    assert_eq!(img.rgba, [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128]);
    assert_eq!(decode_png(&file[..40]), None);
}
