//! Serato's legacy ("DBv2") binary library files.
//!
//! `_Serato_/database V2` and `_Serato_/Subcrates/*.crate` share one layout:
//! a sequence of `[4 byte ASCII tag][u32 big-endian length][payload]`.
//! The tag's first letter gives the payload type: `o` nested tags,
//! `t`/`p` UTF-16BE text/path, `u` u32, `s` u16, `b` one byte bool.

pub const DB_VERSION: &str = "2.0/Serato Scratch LIVE Database";
pub const CRATE_VERSION: &str = "1.0/Serato ScratchLive Crate";
const COLUMNS: [&str; 8] = ["song", "artist", "bpm", "key", "album", "length", "comment", "added"];

pub fn tlv(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
}

pub fn from_utf16(data: &[u8]) -> String {
    let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Iterate over top-level TLV entries: (tag, payload, whole entry incl. header).
pub fn iter_tlv(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos + 8 > data.len() {
            return None;
        }
        let tag = &data[pos..pos + 4];
        let len = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let end = (pos + 8 + len).min(data.len());
        let item = (tag, &data[pos + 8..end], &data[pos..end]);
        pos = end;
        Some(item)
    })
}

// ---------------------------------------------------------------- crates --

/// Build a .crate file. Paths are relative to the drive root, `/`-separated.
pub fn build_crate(tracks: &[String]) -> Vec<u8> {
    let mut out = tlv(b"vrsn", &utf16(CRATE_VERSION));
    let mut osrt = tlv(b"tvcn", &utf16("song"));
    osrt.extend(tlv(b"brev", &[0]));
    out.extend(tlv(b"osrt", &osrt));
    for col in COLUMNS {
        let mut ovct = tlv(b"tvcn", &utf16(col));
        ovct.extend(tlv(b"tvcw", &utf16("0")));
        out.extend(tlv(b"ovct", &ovct));
    }
    for t in tracks {
        out.extend(tlv(b"otrk", &tlv(b"ptrk", &utf16(t))));
    }
    out
}

pub fn read_crate_tracks(data: &[u8]) -> Vec<String> {
    iter_tlv(data)
        .filter(|(tag, _, _)| *tag == b"otrk")
        .flat_map(|(_, payload, _)| {
            iter_tlv(payload)
                .filter(|(t, _, _)| *t == b"ptrk")
                .map(|(_, v, _)| from_utf16(v))
                .collect::<Vec<_>>()
        })
        .collect()
}

// -------------------------------------------------------------- database --

pub struct Database {
    /// Everything before the first track record (version header).
    pub header: Vec<u8>,
    /// (track path if present, raw `otrk` entry). Raw bytes are kept so that
    /// everything Serato stored (BPM, key, analysis, play count...) survives.
    pub records: Vec<(Option<String>, Vec<u8>)>,
}

pub fn parse_database(data: &[u8]) -> Database {
    let mut db = Database { header: Vec::new(), records: Vec::new() };
    for (tag, payload, raw) in iter_tlv(data) {
        if tag == b"otrk" {
            let path = iter_tlv(payload).find(|(t, _, _)| *t == b"pfil").map(|(_, v, _)| from_utf16(v));
            db.records.push((path, raw.to_vec()));
        } else if db.records.is_empty() {
            db.header.extend_from_slice(raw);
        }
    }
    db
}

/// Minimal track record; Serato reads the tags and analyses the file itself.
pub fn build_track_record(path: &str, file_type: &str, time_added: u32) -> Vec<u8> {
    let mut f = tlv(b"ttyp", &utf16(file_type));
    f.extend(tlv(b"pfil", &utf16(path)));
    f.extend(tlv(b"tadd", &utf16(&time_added.to_string())));
    f.extend(tlv(b"uadd", &time_added.to_be_bytes()));
    f.extend(tlv(b"bmis", &[0])); // missing
    f.extend(tlv(b"bcrt", &[0])); // corrupt
    tlv(b"otrk", &f)
}

pub fn build_database(header: &[u8], records: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut out = if header.is_empty() { tlv(b"vrsn", &utf16(DB_VERSION)) } else { header.to_vec() };
    for r in records {
        out.extend(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_roundtrip() {
        let paths = vec!["Music/a.mp3".to_string(), "Music/Ümläut/b.flac".to_string()];
        assert_eq!(read_crate_tracks(&build_crate(&paths)), paths);
    }

    #[test]
    fn database_keeps_foreign_records_byte_exact() {
        let mut inner = tlv(b"pfil", &utf16("x/y.mp3"));
        inner.extend(tlv(b"tbpm", &utf16("128.00")));
        let foreign = tlv(b"otrk", &inner);
        let data = build_database(b"", vec![foreign.clone(), build_track_record("a/b.mp3", "mp3", 1)]);
        let db = parse_database(&data);
        let paths: Vec<_> = db.records.iter().map(|(p, _)| p.clone().unwrap()).collect();
        assert_eq!(paths, ["x/y.mp3", "a/b.mp3"]);
        assert_eq!(db.records[0].1, foreign);
        assert_eq!(build_database(&db.header, db.records.into_iter().map(|(_, r)| r)), data);
    }
}
