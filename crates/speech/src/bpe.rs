//! Whisper's tokens back to text: byte-level BPE decoding from a `tokenizer.json`.
//!
//! Recognition only ever needs ids → text. Each ordinary token's string spells bytes in the byte-level alphabet
//! (GPT-2's): the printable bytes `!`–`~`, `¡`–`¬` and `®`–`ÿ` stand for themselves, and the other 68 bytes, in
//! order, for the characters from U+0100 up. Decoding maps every character back to its byte, joins the bytes of all
//! the tokens, and reads them as UTF-8, so a character split across tokens comes back whole. Added tokens
//! (`<|endoftext|>`, `<|startoftranscript|>`, the language tokens such as `<|en|>`, `<|transcribe|>`,
//! `<|notimestamps|>`, the timestamps) are control tokens and never become text.

use std::collections::HashMap;

use serde_json::Value;

/// The character byte `b` is written as.
pub fn byte_char(b: u8) -> char {
    let printable = matches!(b, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF);
    if printable {
        return char::from(b);
    }
    // The bytes that aren't printable, counted in order, follow U+00FF.
    let before = (0..b).filter(|c| !matches!(c, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF)).count() as u32;
    char::from_u32(256 + before).unwrap_or('\u{FFFD}')
}

/// The byte character `c` stands for, if it is in the alphabet.
pub fn char_byte(c: char) -> Option<u8> {
    let u = u32::from(c);
    if let Ok(b) = u8::try_from(u) {
        return (byte_char(b) == c).then_some(b);
    }
    let n = u.checked_sub(256)? as usize;
    (0..=255u8).filter(|b| !matches!(b, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF)).nth(n)
}

/// A Whisper tokenizer, for decoding.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    /// The bytes of each ordinary token, by id.
    pieces: Vec<Option<Vec<u8>>>,
    /// Added (control) tokens by their text.
    added: HashMap<String, u32>,
    /// Ids that are added tokens.
    control: Vec<bool>,
}

impl Tokenizer {
    /// Reads a Hugging Face `tokenizer.json`: `model.vocab` (token → id) and `added_tokens`.
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("the tokenizer file isn't JSON: {e}"))?;
        let vocab = v.pointer("/model/vocab").and_then(Value::as_object).ok_or("the tokenizer file has no vocabulary")?;
        let back: HashMap<char, u8> = (0..=255u8).map(|b| (byte_char(b), b)).collect();
        let mut pieces: Vec<Option<Vec<u8>>> = Vec::new();
        let put = |id: usize, bytes: Option<Vec<u8>>, pieces: &mut Vec<Option<Vec<u8>>>| {
            if pieces.len() <= id {
                pieces.resize(id + 1, None);
            }
            pieces[id] = bytes;
        };
        for (text, id) in vocab {
            let id = id.as_u64().filter(|i| *i < 1 << 20).ok_or("a token id in the tokenizer file isn't a number")? as usize;
            let bytes: Option<Vec<u8>> = text.chars().map(|c| back.get(&c).copied()).collect();
            put(id, bytes, &mut pieces);
        }
        let mut added = HashMap::new();
        let mut control_ids = Vec::new();
        for t in v.get("added_tokens").and_then(Value::as_array).into_iter().flatten() {
            let (Some(id), Some(text)) = (t.get("id").and_then(Value::as_u64), t.get("content").and_then(Value::as_str)) else { continue };
            if id >= 1 << 20 {
                continue;
            }
            added.insert(text.to_string(), id as u32);
            control_ids.push(id as usize);
        }
        let len = pieces.len().max(control_ids.iter().map(|i| i + 1).max().unwrap_or(0));
        pieces.resize(len, None);
        let mut control = vec![false; len];
        for id in control_ids {
            control[id] = true;
        }
        if added.is_empty() {
            return Err("the tokenizer file has no control tokens: it isn't a Whisper tokenizer".into());
        }
        Ok(Self { pieces, added, control })
    }

    /// The id of control token `text`, such as `<|en|>`.
    pub fn token(&self, text: &str) -> Option<u32> {
        self.added.get(text).copied()
    }

    /// The bytes ordinary token `id` stands for.
    pub fn piece(&self, id: u32) -> Option<&[u8]> {
        self.pieces.get(id as usize)?.as_deref()
    }

    /// Whether `id` is a control token.
    pub fn is_control(&self, id: u32) -> bool {
        self.control.get(id as usize).copied().unwrap_or(false)
    }

    /// The highest id plus one.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    /// Whether there are no tokens.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The language tokens: `(code, id)` for each `<|xx|>` with a two- or three-letter code, by id.
    pub fn languages(&self) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = self
            .added
            .iter()
            .filter_map(|(text, id)| {
                let code = text.strip_prefix("<|")?.strip_suffix("|>")?;
                ((2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())).then(|| (code.to_string(), *id))
            })
            .collect();
        out.sort_by_key(|(_, id)| *id);
        out
    }

    /// The text of `ids`, control tokens left out. Bytes that don't make UTF-8 become U+FFFD.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::new();
        for id in ids {
            if self.is_control(*id) {
                continue;
            }
            if let Some(Some(b)) = self.pieces.get(*id as usize) {
                bytes.extend_from_slice(b);
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spell(bytes: &[u8]) -> String {
        bytes.iter().map(|b| byte_char(*b)).collect()
    }

    #[test]
    fn every_byte_has_its_own_character_and_comes_back() {
        let chars: std::collections::HashSet<char> = (0..=255u8).map(byte_char).collect();
        assert_eq!(chars.len(), 256, "no two bytes share a character");
        for b in 0..=255u8 {
            assert_eq!(char_byte(byte_char(b)), Some(b));
        }
        assert_eq!(byte_char(b'a'), 'a', "printable bytes stand for themselves");
        assert_ne!(byte_char(b' '), ' ', "a space is spelled with a visible character");
        assert_eq!(char_byte('\u{4E00}'), None, "characters outside the alphabet aren't bytes");
    }

    /// Tokens are joined as bytes, so a Hindi letter split across two tokens comes back whole; control tokens
    /// (the prompt, the language, the end) never show.
    #[test]
    fn decoding_joins_bytes_across_tokens_and_drops_control_tokens() {
        let hindi = "नमस्ते".as_bytes();
        let vocab =
            json_vocab(&[(&spell(b"Hello"), 0), (&spell(b" world"), 1), (&spell(&hindi[..2]), 2), (&spell(&hindi[2..]), 3), (&spell(b"!"), 4)]);
        let json = format!(
            r#"{{"model":{{"type":"BPE","vocab":{vocab}}},"added_tokens":[
                {{"id":5,"content":"<|endoftext|>"}},{{"id":6,"content":"<|startoftranscript|>"}},
                {{"id":7,"content":"<|en|>"}},{{"id":8,"content":"<|hi|>"}},{{"id":9,"content":"<|transcribe|>"}},
                {{"id":10,"content":"<|notimestamps|>"}},{{"id":11,"content":"<|0.00|>"}}]}}"#
        );
        let t = Tokenizer::from_json(json.as_bytes()).unwrap();
        assert_eq!(t.decode(&[6, 7, 9, 10, 0, 1, 4, 5]), "Hello world!");
        assert_eq!(t.decode(&[8, 2, 3]), "नमस्ते", "a character split across tokens is whole");
        assert_eq!(t.decode(&[2]), "\u{FFFD}", "half a character alone is a replacement character, not a panic");
        assert_eq!(t.token("<|hi|>"), Some(8));
        assert!(t.is_control(5) && !t.is_control(0));
        let langs: Vec<String> = t.languages().into_iter().map(|(c, _)| c).collect();
        assert_eq!(langs, ["en", "hi"], "timestamps and the prompt tokens aren't languages");
        assert!(Tokenizer::from_json(b"{}").is_err());
    }

    fn json_vocab(entries: &[(&str, u32)]) -> String {
        let map: serde_json::Map<String, Value> = entries.iter().map(|(k, v)| (k.to_string(), Value::from(*v))).collect();
        Value::Object(map).to_string()
    }
}
