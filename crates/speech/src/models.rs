//! The speech models TuraWord can download: OpenAI's multilingual Whisper, as published on Hugging Face, pinned to
//! one revision with the size and SHA-256 of every file.

/// One file of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// A model TuraWord offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// The id commands take: `base`, `tiny`.
    pub id: &'static str,
    /// Its name as shown.
    pub name: &'static str,
    /// The Hugging Face repository.
    pub repo: &'static str,
    /// The commit the files are taken from.
    pub revision: &'static str,
    pub licence: &'static str,
    pub files: &'static [ModelFile],
    /// About how much memory it takes once loaded, bytes.
    pub memory: u64,
}

const TOKENIZER: ModelFile =
    ModelFile { name: "tokenizer.json", size: 2_480_466, sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566" };

/// The models, the default first.
pub const MODELS: &[ModelInfo] = &[
    ModelInfo {
        id: "base",
        name: "Whisper base (multilingual)",
        repo: "openai/whisper-base",
        revision: "e37978b90ca9030d5170a5c07aadb050351a65bb",
        licence: "Apache-2.0",
        files: &[
            ModelFile { name: "config.json", size: 1_983, sha256: "a153c53883a6799b6f056b4a8d1a515c9926d03994682ba88a7616618d7da0c1" },
            TOKENIZER,
            ModelFile { name: "model.safetensors", size: 290_403_936, sha256: "07cadb9f25677c8d50df603e66a98fbd842cce45047139baeb16e6219a1e807b" },
        ],
        memory: 500 << 20,
    },
    ModelInfo {
        id: "tiny",
        name: "Whisper tiny (multilingual)",
        repo: "openai/whisper-tiny",
        revision: "169d4a4341b33bc18d8881c4b69c2e104e1cc0af",
        licence: "Apache-2.0",
        files: &[
            ModelFile { name: "config.json", size: 1_983, sha256: "ffdccec4f3211f4c63310f2b7098f309fe70f3952cedc5e4d11e43f5b2379b98" },
            TOKENIZER,
            ModelFile { name: "model.safetensors", size: 151_061_672, sha256: "7ebd0e69e78190ffe1438491fa05cc1f5c1aa3a4c4db3bc1723adbb551ea2395" },
        ],
        memory: 300 << 20,
    },
    ModelInfo {
        id: "small",
        name: "Whisper small (multilingual)",
        repo: "openai/whisper-small",
        revision: "973afd24965f72e36ca33b3055d56a652f456b4d",
        licence: "Apache-2.0",
        files: &[
            ModelFile { name: "config.json", size: 1_967, sha256: "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4" },
            TOKENIZER,
            ModelFile { name: "model.safetensors", size: 966_995_080, sha256: "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b" },
        ],
        memory: 1_500 << 20,
    },
];

/// The default model's id.
pub const DEFAULT_MODEL: &str = "base";

/// The model `id`.
pub fn model(id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.id == id)
}

impl ModelInfo {
    /// Bytes to download.
    pub fn download_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// The page the files come from.
    pub fn source(&self) -> String {
        format!("https://huggingface.co/{}", self.repo)
    }

    /// Where file `name` is downloaded from.
    pub fn url(&self, name: &str) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{name}", self.repo, self.revision)
    }
}

/// A size in megabytes, as people read it: `293 MB`.
pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes as f64 / 1_000_000.0).round())
}

/// Whisper's language codes and their English names: the languages the picker offers, the most asked-for first.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("hi", "Hindi"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ar", "Arabic"),
    ("bn", "Bengali"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("ur", "Urdu"),
    ("mr", "Marathi"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("it", "Italian"),
    ("ko", "Korean"),
];

/// Every code the multilingual models know (Whisper's 99 languages, plus Cantonese in the later models' list,
/// which these models don't have and so is left out).
const KNOWN: &[&str] = &[
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it", "id", "hi", "fi", "vi", "he", "uk", "el", "ms",
    "cs", "ro", "da", "hu", "ta", "no", "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn",
    "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si", "km", "sn", "yo", "so", "af", "oc", "ka", "be",
    "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo", "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln", "ha",
    "ba", "jw", "su",
];

/// The Whisper code for a BCP 47 tag (`hi-IN` → `hi`, `nb-NO` → `no`), when the models know the language.
pub fn whisper_code(tag: &str) -> Option<&'static str> {
    let primary = tag.split(['-', '_']).next()?.to_ascii_lowercase();
    let primary = match primary.as_str() {
        "nb" => "no",
        "iw" => "he",
        "jv" => "jw",
        "fil" => "tl",
        other => other,
    };
    KNOWN.iter().copied().find(|c| *c == primary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_map_to_the_models_languages() {
        assert_eq!(whisper_code("hi-IN"), Some("hi"));
        assert_eq!(whisper_code("en-GB"), Some("en"));
        assert_eq!(whisper_code("nb-NO"), Some("no"));
        assert_eq!(whisper_code("tlh"), None, "a language the models don't know");
        assert!(LANGUAGES.iter().all(|(c, _)| whisper_code(c) == Some(*c)), "the picker offers only known languages");
    }
}
