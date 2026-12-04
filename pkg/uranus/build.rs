use std::{env, fmt::Write, fs, path::PathBuf};

use serde_json::Value;
use slint_build::CompilerConfiguration;

const THEMES: &str = "../content/themes/themes.json";
const ROLES: &[(&str, &str)] = &[
    ("canvas", "background"),
    ("inset", "muted.background"),
    ("floating", "popover.background"),
    ("edge", "border"),
    ("foreground", "foreground"),
    ("muted", "muted.foreground"),
    ("primary-ink", "primary.foreground"),
    ("blue", "primary.background"),
    ("yellow", "base.yellow"),
    ("cyan", "base.cyan"),
    ("purple", "base.magenta"),
    ("green", "success.background"),
    ("red", "danger.background"),
    ("orange", "warning.background"),
];

fn main() {
    println!("cargo:rerun-if-changed={THEMES}");
    let source: Value =
        serde_json::from_str(include_str!("../content/themes/themes.json")).expect("valid theme catalog");
    let themes = source["themes"].as_array().expect("theme catalog entries");
    let mut slint = String::from(
        "import { UOptionData } from \"@sleek-options\";\nexport struct MobilePalette { name: string, light: bool,",
    );
    for (role, _) in ROLES {
        write!(slint, "{role}: color,").expect("write Slint palette field");
    }
    slint.push_str("}\nexport global MobilePalettes { out property <[MobilePalette]> items: [\n");
    for theme in themes {
        let name = theme["name"].as_str().expect("theme name");
        let light = theme["mode"] == "light";
        write!(slint, "{{ name: {name:?}, light: {light},").expect("write Slint palette name");
        for (role, key) in ROLES {
            let color = theme["colors"][key].as_str().expect(key);
            assert!(
                color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()),
                "invalid color for {name}: {key}"
            );
            write!(slint, "{role}: {color},").expect("write Slint palette color");
        }
        slint.push_str("},\n");
    }
    slint.push_str("]; out property <[UOptionData]> options: [\n");
    for theme in themes {
        let name = theme["name"].as_str().expect("theme name");
        writeln!(slint, "{{ text: {name:?}, value: {name:?}, enabled: true }},").expect("write Slint palette option");
    }
    slint.push_str("]; }\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory")).join("mobile-palettes.slint");
    fs::write(&output, slint).expect("write Slint theme catalog");
    let options = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("crate directory"))
        .join("vendor/sleek-ui/widgets/common/structs.slint");
    let configuration = CompilerConfiguration::new().with_library_paths(
        [
            ("mobile-palettes".to_owned(), output),
            ("sleek-options".to_owned(), options),
        ]
        .into(),
    );
    slint_build::compile_with_config("ui/app.slint", configuration)
        .expect("The mobile interface's Slint files must compile");
}
