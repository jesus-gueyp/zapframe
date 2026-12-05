//! Pure-Rust ISO-BMFF box walker.

/// One box found while walking the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxInfo {
    pub kind: [u8; 4],
    /// Slash-joined fourcc path, e.g. `moov/trak/mdia`.
    pub path: String,
    pub depth: usize,
    /// Offset of the box header in the file.
    pub start: usize,
    /// Offset of the first payload byte (after header, and the full-box prefix of `meta`).
    pub payload_start: usize,
    /// Offset one past the last byte of the box.
    pub end: usize,
    /// True when the walker descended into this box.
    pub container: bool,
}

impl BoxInfo {
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.kind).into_owned()
    }
}

const CONTAINERS: &[&[u8; 4]] = &[
    b"moov", b"trak", b"mdia", b"minf", b"stbl", b"edts", b"dinf", b"udta", b"mvex", b"moof",
    b"traf", b"ilst", b"meta",
];

/// Walk every box recursively (moov, trak, udta, meta, ilst and so on), in file order.
pub fn walk_boxes(data: &[u8]) -> Result<Vec<BoxInfo>, String> {
    let mut out = Vec::new();
    walk(data, 0, data.len(), 0, "", false, &mut out)?;
    Ok(out)
}

fn walk(
    data: &[u8],
    mut pos: usize,
    end: usize,
    depth: usize,
    parent: &str,
    in_ilst: bool,
    out: &mut Vec<BoxInfo>,
) -> Result<(), String> {
    while pos < end {
        if end - pos < 8 {
            return Err(format!("truncated box header at offset {pos}"));
        }
        let size32 = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let mut header = 8usize;
        let size = match size32 {
            0 => end - pos,
            1 => {
                if end - pos < 16 {
                    return Err(format!("truncated 64-bit box header at offset {pos}"));
                }
                header = 16;
                u64::from_be_bytes(data[pos + 8..pos + 16].try_into().unwrap()) as usize
            }
            n => n,
        };
        if kind == *b"uuid" {
            header += 16;
        }
        if size < header || size > end - pos {
            return Err(format!(
                "box '{}' at offset {pos} has invalid size {size}",
                String::from_utf8_lossy(&kind)
            ));
        }
        let name = String::from_utf8_lossy(&kind).into_owned();
        let path = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        // Children of `ilst` are tag boxes (any fourcc) that wrap `data` boxes.
        let container = in_ilst || CONTAINERS.contains(&&kind);
        let payload_start = if kind == *b"meta" && !in_ilst {
            pos + header + 4
        } else {
            pos + header
        };
        let box_end = pos + size;
        out.push(BoxInfo {
            kind,
            path: path.clone(),
            depth,
            start: pos,
            payload_start: payload_start.min(box_end),
            end: box_end,
            container,
        });
        if container && payload_start < box_end {
            // A `data` box inside an ilst item is a leaf.
            if !(in_ilst && kind == *b"data") {
                walk(
                    data,
                    payload_start,
                    box_end,
                    depth + 1,
                    &path,
                    kind == *b"ilst" || (in_ilst && kind != *b"data"),
                    out,
                )?;
            }
        }
        pos = box_end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn walks_nested_boxes_in_order() {
        let udta = bx(b"udta", &bx(b"free", b"hi"));
        let moov = bx(b"moov", &udta);
        let mut file = bx(b"ftyp", b"isom");
        file.extend(moov);
        file.extend(bx(b"mdat", b"xx"));
        let boxes = walk_boxes(&file).unwrap();
        let paths: Vec<_> = boxes.iter().map(|b| b.path.as_str()).collect();
        assert_eq!(
            paths,
            ["ftyp", "moov", "moov/udta", "moov/udta/free", "mdat"]
        );
    }

    #[test]
    fn rejects_bad_size() {
        let mut v = bx(b"moov", b"abcd");
        v[3] = 200;
        assert!(walk_boxes(&v).is_err());
    }
}
