//! The Craft App Suite as releases know it: each app's id, name and repository.
//!
//! An app that updates itself takes its own entry (`suite::PHOTOCRAFT`); the launcher takes all
//! of them. Installers use the list to tell a Craft App's package from anyone else's.

use crate::app::App;

/// The GitHub owner the suite's other apps are looked up under. TuraWord updates only itself,
/// from its own repository, and never fetches the other suite apps.
macro_rules! suite_owner {
    () => {
        "atulteotia-turacoz"
    };
}

/// `<owner>/`, the start of every suite repository's name.
pub const SUITE_REPO_PREFIX: &str = concat!(suite_owner!(), "/");

/// PhotoCraft, the image editor.
pub const PHOTOCRAFT: App = App::new("photocraft", "PhotoCraft", "Image editing", concat!(suite_owner!(), "/photocraft"));
/// VectorCraft, the vector illustration app.
pub const VECTORCRAFT: App = App::new("vectorcraft", "VectorCraft", "Vector illustration", concat!(suite_owner!(), "/vectorcraft"));
/// FilmCraft, the video editor.
pub const FILMCRAFT: App = App::new("filmcraft", "FilmCraft", "Video editing, color and sound", concat!(suite_owner!(), "/filmcraft"));
/// LightCraft, the photo library and raw developer.
pub const LIGHTCRAFT: App = App::new("lightcraft", "LightCraft", "Photo library and raw development", concat!(suite_owner!(), "/lightcraft"));
/// PdfCraft, the PDF reader and organizer (formerly PrintCraft).
pub const PDFCRAFT: App = App {
    former_ids: &["printcraft"],
    former_names: &["PrintCraft"],
    ..App::new("pdfcraft", "PdfCraft", "Reading, organizing and protecting PDFs", concat!(suite_owner!(), "/pdfcraft"))
};
/// EffectCraft, the motion graphics app.
pub const EFFECTCRAFT: App = App::new("effectcraft", "EffectCraft", "Motion graphics and visual effects", concat!(suite_owner!(), "/effectcraft"));
/// DesignCraft, the page layout app.
pub const DESIGNCRAFT: App = App::new("designcraft", "DesignCraft", "Page layout and publishing", concat!(suite_owner!(), "/designcraft"));
/// FigCraft, the interface design app.
pub const FIGCRAFT: App = App::new("figcraft", "FigCraft", "Interface design and prototyping", concat!(suite_owner!(), "/figcraft"));
/// WordCraft, the writing and document design app.
pub const WORDCRAFT: App = App::new("wordcraft", "WordCraft", "Writing and document design", concat!(suite_owner!(), "/wordcraft"));
/// SoundCraft, the audio app.
pub const SOUNDCRAFT: App = App::new("soundcraft", "SoundCraft", "Recording, editing and mixing audio", concat!(suite_owner!(), "/soundcraft"));
/// DeckCraft, the presentation app.
pub const DECKCRAFT: App = App::new("deckcraft", "DeckCraft", "Presentations and slide shows", concat!(suite_owner!(), "/deckcraft"));
/// CADCraft, the computer-aided design app.
pub const CADCRAFT: App = App::new("cadcraft", "CADCraft", "Computer-aided design and drafting", concat!(suite_owner!(), "/cadcraft"));
/// GridCraft, the spreadsheet app.
pub const GRIDCRAFT: App = App::new("gridcraft", "GridCraft", "Spreadsheets and data", concat!(suite_owner!(), "/gridcraft"));

/// ArtCraft Launcher, described like a Craft App so it updates itself with the same machinery
/// (asset names `artcraft-launcher-<ver>-…`, bundle id `ai.storyteller.artcraft-launcher`,
/// `ArtCraft Launcher.app`). Not part of [`SUITE`].
pub const LAUNCHER: App =
    App::new("artcraft-launcher", "ArtCraft Launcher", "Installs and updates the Craft App Suite", concat!(suite_owner!(), "/craft-launcher"));

/// The Craft App Suite, in getartcraft.com's display order.
pub const SUITE: [App; 13] = [
    PHOTOCRAFT,
    VECTORCRAFT,
    FILMCRAFT,
    LIGHTCRAFT,
    PDFCRAFT,
    EFFECTCRAFT,
    DESIGNCRAFT,
    FIGCRAFT,
    WORDCRAFT,
    SOUNDCRAFT,
    DECKCRAFT,
    CADCRAFT,
    GRIDCRAFT,
];

/// The suite's app with this id.
pub fn by_id(id: &str) -> Option<&'static App> {
    SUITE.iter().find(|a| a.id == id)
}
