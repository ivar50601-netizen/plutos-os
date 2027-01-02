use crate::deck::Deck;
use crate::doc::{AssetId, Document};
use crate::sheet::Workbook;
use crate::{DocError, MAX_ASSET_BYTES, MAX_BODY_BYTES, MAX_UNPACKED_BYTES};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};

const MAX_ENTRIES: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Doc,
    Sheet,
    Deck,
}

impl Kind {
    /// `.pikkodoc`, `.pikkosheet` or `.pikkoslides`.
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Doc => "pikkodoc",
            Kind::Sheet => "pikkosheet",
            Kind::Deck => "pikkoslides",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Doc(Document),
    Sheet(Workbook),
    Deck(Deck),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub kind: Kind,
    pub body: Body,
    pub assets: BTreeMap<AssetId, Vec<u8>>,
}

fn malformed(why: &str) -> DocError {
    DocError::Malformed(why.to_string())
}

fn parse_body(json: &[u8]) -> Result<(Kind, Body), DocError> {
    let value: serde_json::Value = serde_json::from_slice(json)
        .map_err(|e| DocError::Malformed(format!("the body is not valid ({e})")))?;
    let obj = value
        .as_object()
        .ok_or_else(|| malformed("the body is not an object"))?;
    let kind = if obj.contains_key("blocks") {
        Kind::Doc
    } else if obj.contains_key("sheets") {
        Kind::Sheet
    } else if obj.contains_key("slides") {
        Kind::Deck
    } else {
        return Err(malformed("it is not a document, a workbook or a deck"));
    };
    // serde ignores extra fields on a unit variant of a tagged enum, so check page breaks by hand.
    if let Some(blocks) = obj.get("blocks").and_then(|b| b.as_array()) {
        let stray = blocks.iter().any(|b| {
            b.get("type").and_then(|t| t.as_str()) == Some("page_break")
                && b.as_object().is_some_and(|o| o.len() != 1)
        });
        if stray {
            return Err(malformed("a page break has extra fields"));
        }
    }
    let bad = |e: serde_json::Error| {
        DocError::Malformed(format!("the body does not match the format ({e})"))
    };
    let body = match kind {
        Kind::Doc => Body::Doc(serde_json::from_value(value).map_err(bad)?),
        Kind::Sheet => Body::Sheet(serde_json::from_value(value).map_err(bad)?),
        Kind::Deck => Body::Deck(serde_json::from_value(value).map_err(bad)?),
    };
    Ok((kind, body))
}

fn entry_name_ok(name: &str) -> Result<(), DocError> {
    if name.starts_with('/')
        || name.contains('\\')
        || name
            .split('/')
            .any(|p| p == ".." || p == "." || p.is_empty())
    {
        return Err(DocError::Refused(
            "a file inside it has an unsafe path".into(),
        ));
    }
    Ok(())
}

/// Read one entry, counting the bytes actually produced and never trusting the declared size.
fn read_capped<R: Read>(r: R, cap: usize, what: &'static str) -> Result<Vec<u8>, DocError> {
    let mut out = Vec::new();
    r.take(cap as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| malformed("a part of the file cannot be read"))?;
    if out.len() > cap {
        return Err(DocError::TooBig(what));
    }
    Ok(out)
}

/// Unpack and parse a container. Structure and size are checked here; `validate` checks content.
pub fn load(bytes: &[u8]) -> Result<Container, DocError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| malformed("it is not a Plutos file"))?;
    if zip.len() > MAX_ENTRIES {
        return Err(DocError::TooBig("it holds too many parts"));
    }
    let mut unpacked: usize = 0;
    let mut body_json: Option<Vec<u8>> = None;
    let mut assets: BTreeMap<AssetId, Vec<u8>> = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip
            .by_index(i)
            .map_err(|_| malformed("a part of the file cannot be read"))?;
        let name = f.name().to_string();
        entry_name_ok(&name)?;
        if f.is_dir() {
            return Err(DocError::Refused("it holds a folder entry".into()));
        }
        let (cap, what) = if name == "body.json" {
            (MAX_BODY_BYTES, "the text part is over 5 MB")
        } else if let Some(hex) = name.strip_prefix("assets/") {
            if !AssetId(hex.to_string()).is_well_formed() {
                return Err(DocError::Refused(
                    "a picture inside it has an unexpected name".into(),
                ));
            }
            (MAX_ASSET_BYTES, "a picture is over 20 MB")
        } else {
            return Err(DocError::Refused(
                "it holds a file that does not belong".into(),
            ));
        };
        // A declared size over the cap is refused early; a small declared size is never believed.
        if f.size() > cap as u64 {
            return Err(DocError::TooBig(what));
        }
        let remaining = MAX_UNPACKED_BYTES - unpacked;
        let data = if remaining < cap {
            read_capped(&mut f, remaining, "it unpacks to over 64 MB")?
        } else {
            read_capped(&mut f, cap, what)?
        };
        unpacked += data.len();
        if name == "body.json" {
            if body_json.is_some() {
                return Err(DocError::Refused("it holds two text parts".into()));
            }
            body_json = Some(data);
        } else {
            let id = AssetId(name["assets/".len()..].to_string());
            if assets.insert(id, data).is_some() {
                return Err(DocError::Refused("it holds the same picture twice".into()));
            }
        }
    }
    let body_json = body_json.ok_or_else(|| malformed("it has no text part"))?;
    let (kind, body) = parse_body(&body_json)?;
    Ok(Container { kind, body, assets })
}

/// Read a container's body and nothing else: no picture is unpacked. For a
/// glance at a file nobody asked to open, so `cap` may be under
/// [`MAX_BODY_BYTES`] and the list of parts is counted before it is read.
/// Neither the pictures nor the content are checked: what comes back is for
/// looking at, never for an editor.
pub fn load_body<R: Read + Seek>(mut r: R, cap: usize) -> Result<(Kind, Body), DocError> {
    // The end of a zip that `save` wrote: 22 bytes, with the number of parts.
    let mut end = [0u8; 22];
    r.seek(SeekFrom::End(-22))
        .and_then(|_| r.read_exact(&mut end))
        .map_err(|_| malformed("it is not a Plutos file"))?;
    if end[..4] != *b"PK\x05\x06" {
        return Err(malformed("it is not a Plutos file"));
    }
    if usize::from(u16::from_le_bytes([end[10], end[11]])) > MAX_ENTRIES {
        return Err(DocError::TooBig("it holds too many parts"));
    }
    let mut zip = zip::ZipArchive::new(r).map_err(|_| malformed("it is not a Plutos file"))?;
    let what = "the text part is too big";
    let f = zip
        .by_name("body.json")
        .map_err(|_| malformed("it has no text part that can be read"))?;
    if f.size() > cap as u64 {
        return Err(DocError::TooBig(what));
    }
    parse_body(&read_capped(f, cap, what)?)
}

/// Validate, then pack a container.
pub fn save(c: &Container) -> Result<Vec<u8>, DocError> {
    crate::validate::validate(c)?;
    let json = match &c.body {
        Body::Doc(d) => serde_json::to_vec(d),
        Body::Sheet(s) => serde_json::to_vec(s),
        Body::Deck(d) => serde_json::to_vec(d),
    }
    .map_err(|_| malformed("the content cannot be written"))?;
    let mut out = Cursor::new(Vec::new());
    let mut w = zip::ZipWriter::new(&mut out);
    let deflate = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let werr = |_| malformed("the file cannot be written");
    w.start_file("body.json", deflate).map_err(werr)?;
    w.write_all(&json)
        .map_err(|_| malformed("the file cannot be written"))?;
    for (id, bytes) in &c.assets {
        w.start_file(format!("assets/{}", id.0), stored)
            .map_err(werr)?;
        w.write_all(bytes)
            .map_err(|_| malformed("the file cannot be written"))?;
    }
    w.finish().map_err(werr)?;
    Ok(out.into_inner())
}
