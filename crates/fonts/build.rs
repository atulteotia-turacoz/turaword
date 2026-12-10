//! Optional craft-fonts build input (https://github.com/storytold/craft-fonts, recipe from its
//! `docs/integration.md`). With `CRAFT_FONTS_DIR=<checkout>` the fonts in its
//! `fonts/manifest.txt` are embedded as `CRAFT_FONTS`; unset, `CRAFT_FONTS` is empty. Web
//! (wasm32) builds embed only the Georgian interface face (about 230 KB), to stay within the web
//! size budget; the Japanese one is 4.7 MB. With `CRAFT_FONTS_REQUIRED` (releases), a native
//! build also fails when the checkout has no font for a CJK interface language (Japanese,
//! Simplified Chinese), as an outdated pin once did (#241). It only reads the local checkout: no
//! network.
//!
//! The same checkout's `fonts/document-substitutes-manifest.txt` lists the open fonts drawn in
//! place of the proprietary fonts documents ask for (Carlito for Calibri, Liberation Sans for
//! Arial…). They are embedded as `DOCUMENT_SUBSTITUTE_FONTS`, in web builds too except the
//! families in [`NATIVE_ONLY_SUBSTITUTES`]. Without the file the table is empty, with a warning,
//! or an error under `CRAFT_FONTS_REQUIRED`.
use std::fmt::Write as _;
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_DIR");
    println!("cargo::rerun-if-env-changed=CRAFT_FONTS_REQUIRED");
    let required = std::env::var_os("CRAFT_FONTS_REQUIRED").is_some();
    let wasm = std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|a| a == "wasm32");
    let dir = std::env::var_os("CRAFT_FONTS_DIR").map(PathBuf::from);
    let mut src = String::from("pub static CRAFT_FONTS: &[CraftFont] = &[\n");
    if let Some(dir) = &dir {
        // Arabic and Georgian interface faces are small, so the web build keeps them too.
        let keep = |_: &str, scripts: &str| !wasm || scripts.split(',').any(|s| matches!(s.trim(), "Arab" | "Geor"));
        match entries(dir, "fonts/manifest.txt", keep) {
            Ok((entries, covered)) => {
                src.push_str(&entries);
                // Each CJK interface language needs its own face: without the Chinese one, Chinese
                // menus fall back to the Japanese face and show boxes for simplified hanzi (#241).
                if required && !wasm {
                    for s in REQUIRED_SCRIPTS.iter().filter(|s| !covered.iter().any(|c| c == *s)) {
                        println!("cargo::error=CRAFT_FONTS_DIR={}: no {s} font in fonts/manifest.txt (craft-fonts too old?)", dir.display());
                    }
                }
            }
            Err(e) if required => println!("cargo::error=CRAFT_FONTS_DIR={}: {e}", dir.display()),
            Err(e) => println!("cargo::warning=building without craft-fonts: CRAFT_FONTS_DIR={}: {e}", dir.display()),
        }
    }
    src.push_str("];\npub static DOCUMENT_SUBSTITUTE_FONTS: &[CraftFont] = &[\n");
    if let Some(dir) = &dir {
        let keep = |family: &str, _: &str| !wasm || !NATIVE_ONLY_SUBSTITUTES.contains(&family);
        match entries(dir, SUBSTITUTES_MANIFEST, keep) {
            Ok((entries, _)) => src.push_str(&entries),
            Err(e) if required => println!("cargo::error=CRAFT_FONTS_DIR={}: {e}", dir.display()),
            Err(e) => println!("cargo::warning=building without the document substitute fonts: CRAFT_FONTS_DIR={}: {e}", dir.display()),
        }
    }
    src.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("craft_fonts.rs");
    if let Err(e) = std::fs::write(&out, src) {
        println!("cargo::error=writing {}: {e}", out.display());
    }
}

/// Scripts a release build (`CRAFT_FONTS_REQUIRED`, native) must embed a font for: the CJK
/// interface languages' (Japanese, Simplified Chinese).
const REQUIRED_SCRIPTS: &[&str] = &["Jpan", "Hans"];

/// The document substitute fonts' manifest, in the craft-fonts checkout.
const SUBSTITUTES_MANIFEST: &str = "fonts/document-substitutes-manifest.txt";

/// Substitute families the web build leaves out: look-alikes too large for what they add (EB
/// Garamond is 1.6 MB); the web draws their fonts in its generic substitutes instead.
const NATIVE_ONLY_SUBSTITUTES: &[&str] = &["EB Garamond"];

/// One `CraftFont { .. }` initialiser per line of the manifest `name` in `dir` that `keep`
/// (family, scripts) accepts, and the scripts the embedded fonts cover.
fn entries(dir: &std::path::Path, name: &str, keep: impl Fn(&str, &str) -> bool) -> Result<(String, Vec<String>), String> {
    let manifest = dir.join(name);
    println!("cargo::rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let mut out = String::new();
    let mut covered = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split(" | ").map(str::trim).collect();
        let [family, style, file, scripts, ..] = f.as_slice() else {
            return Err(format!("malformed manifest line: {line}"));
        };
        if !keep(family, scripts) {
            continue;
        }
        let path = dir.join(file).canonicalize().map_err(|e| format!("{file}: {e}"))?;
        println!("cargo::rerun-if-changed={}", path.display());
        covered.extend(scripts.split(',').map(|s| s.trim().to_string()));
        let scripts: Vec<String> = scripts.split(',').map(|s| format!("{:?}", s.trim())).collect();
        let _ = writeln!(
            out,
            "    CraftFont {{ family: {family:?}, style: {style:?}, scripts: &[{}], bytes: include_bytes!({:?}) }},",
            scripts.join(", "),
            path.display().to_string(),
        );
    }
    Ok((out, covered))
}
