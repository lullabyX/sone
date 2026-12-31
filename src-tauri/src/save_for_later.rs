use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::SoneError;

pub const SAVE_FOR_LATER_TYPES: [&str; 5] = ["tracks", "albums", "artists", "playlists", "videos"];
pub const MAX_ID_PAGES: usize = 100;
const MAX_REFS_PER_REQUEST: usize = 20;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SaveForLaterRef {
    #[serde(rename = "type")]
    pub item_type: String,
    pub id: String,
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SaveForLaterPage {
    pub data: Vec<Value>,
    pub included: Vec<Value>,
    pub next_cursor: Option<String>,
}

fn invalid(body: String) -> SoneError {
    SoneError::Api { status: 400, body }
}

pub fn validate_refs(refs: &[SaveForLaterRef]) -> Result<(), SoneError> {
    if refs.is_empty() || refs.len() > MAX_REFS_PER_REQUEST {
        return Err(invalid(format!(
            "expected 1-{MAX_REFS_PER_REQUEST} items, got {}",
            refs.len()
        )));
    }
    for r in refs {
        if !SAVE_FOR_LATER_TYPES.contains(&r.item_type.as_str()) {
            return Err(invalid(format!("unsupported item type: {}", r.item_type)));
        }
        if r.id.trim().is_empty() {
            return Err(invalid(format!("empty id for {}", r.item_type)));
        }
    }
    Ok(())
}

pub fn mutation_body(refs: &[SaveForLaterRef]) -> Value {
    json!({ "data": refs })
}

pub fn next_cursor(doc: &Value) -> Option<String> {
    let links = doc.get("links")?;
    if let Some(cursor) = links
        .pointer("/meta/nextCursor")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        return Some(cursor.to_string());
    }
    let next = links.get("next")?.as_str()?;
    let query = next.split_once('?')?.1;
    let query = query.split_once('#').map_or(query, |(q, _)| q);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| form_decode(k) == "page[cursor]")
        .map(|(_, v)| form_decode(v))
        .filter(|c| !c.is_empty())
}

pub fn form_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
                continue;
            }
            (b'+', _) => out.push(b' '),
            (b, _) => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resource_key(resource: &Value) -> Option<(&str, &str)> {
    Some((
        resource.get("type")?.as_str()?,
        resource.get("id")?.as_str()?,
    ))
}

fn array_of(doc: &Value, key: &str) -> Vec<Value> {
    doc.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn refs_from_doc(doc: &Value) -> Vec<SaveForLaterRef> {
    doc.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let (item_type, id) = resource_key(r)?;
            Some(SaveForLaterRef {
                item_type: item_type.to_string(),
                id: id.to_string(),
            })
        })
        .collect()
}

pub fn page_from_doc(doc: Value) -> SaveForLaterPage {
    SaveForLaterPage {
        next_cursor: next_cursor(&doc),
        data: array_of(&doc, "data"),
        included: array_of(&doc, "included"),
    }
}

pub fn track_ids(page: &SaveForLaterPage) -> Vec<String> {
    page.data
        .iter()
        .filter_map(resource_key)
        .filter(|(t, _)| *t == "tracks")
        .map(|(_, id)| id.to_string())
        .collect()
}

fn merge_relationships(old: &Value, new: &mut Value) {
    let Some(old_rels) = old.get("relationships").and_then(Value::as_object) else {
        return;
    };
    let Some(obj) = new.as_object_mut() else {
        return;
    };
    let mut merged = old_rels.clone();
    if let Some(Value::Object(new_rels)) = obj.remove("relationships") {
        for (k, v) in new_rels {
            if v.get("data").is_some() || !merged.contains_key(&k) {
                merged.insert(k, v);
            }
        }
    }
    obj.insert("relationships".into(), Value::Object(merged));
}

fn position_of(included: &[Value], key: (&str, &str)) -> Option<usize> {
    included.iter().position(|r| resource_key(r) == Some(key))
}

pub fn merge_tracks_doc(page: &mut SaveForLaterPage, tracks_doc: Value) {
    for mut resource in array_of(&tracks_doc, "data") {
        let Some((t, id)) = resource_key(&resource).map(|(t, id)| (t.to_string(), id.to_string()))
        else {
            continue;
        };
        match position_of(&page.included, (&t, &id)) {
            Some(i) => {
                merge_relationships(&page.included[i], &mut resource);
                page.included[i] = resource;
            }
            None => page.included.push(resource),
        }
    }
    for resource in array_of(&tracks_doc, "included") {
        let Some(key) = resource_key(&resource) else {
            continue;
        };
        if position_of(&page.included, key).is_none() {
            page.included.push(resource);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mutation_body_shape() {
        let b = mutation_body(&[SaveForLaterRef {
            item_type: "albums".into(),
            id: "282500342".into(),
        }]);
        assert_eq!(b, json!({"data":[{"type":"albums","id":"282500342"}]}));
    }

    #[test]
    fn validate_refs_rules() {
        let ok = SaveForLaterRef {
            item_type: "playlists".into(),
            id: "0018a730b22362afee1db40a1f0d38".into(),
        };
        assert!(validate_refs(std::slice::from_ref(&ok)).is_ok());
        assert!(validate_refs(&[]).is_err());
        assert!(validate_refs(&vec![ok.clone(); 21]).is_err());
        assert!(validate_refs(&[SaveForLaterRef {
            item_type: "mixes".into(),
            id: "x".into()
        }])
        .is_err());
        assert!(validate_refs(&[SaveForLaterRef {
            item_type: "albums".into(),
            id: "".into()
        }])
        .is_err());
    }

    #[test]
    fn next_cursor_reads_meta_then_next_link() {
        assert_eq!(
            next_cursor(&json!({"links":{"self":"/x","meta":{"nextCursor":"abc"}}})).as_deref(),
            Some("abc")
        );
        assert_eq!(
            next_cursor(
                &json!({"links":{"self":"/x","next":"/x?include=items&page%5Bcursor%5D=q%2Fz"}})
            )
            .as_deref(),
            Some("q/z")
        );
        assert_eq!(next_cursor(&json!({"links":{"self":"/x"}})), None);
    }

    #[test]
    fn next_cursor_decodes_next_link_forms() {
        let next = |n: &str| next_cursor(&json!({"links":{"next":n}}));
        assert_eq!(
            next("/x?page[cursor]=a+b%3D%3D#f").as_deref(),
            Some("a b==")
        );
        assert_eq!(
            next("/x?page%5Bcursor%5D=%E2%9C%93%zz").as_deref(),
            Some("\u{2713}%zz")
        );
        assert_eq!(next("/x?page[cursor]=%+1").as_deref(), Some("% 1"));
        assert_eq!(next("/x?include=items").as_deref(), None);
    }

    #[test]
    fn refs_and_track_ids_from_doc() {
        let doc = json!({"data":[{"id":"1","type":"tracks","meta":{"addedAt":"t"}},{"id":"2","type":"albums","meta":{"addedAt":"t"}}],"links":{"self":"/x"}});
        assert_eq!(refs_from_doc(&doc).len(), 2);
        let page = page_from_doc(doc);
        assert_eq!(track_ids(&page), vec!["1".to_string()]);
    }

    #[test]
    fn merge_tracks_doc_replaces_and_dedupes() {
        let mut page = page_from_doc(json!({"data":[{"id":"1","type":"tracks"}],"included":[
            {"id":"1","type":"tracks","relationships":{"artists":{"data":[{"id":"9","type":"artists"}]}}},
            {"id":"a1","type":"artworks"}],"links":{"self":"/x"}}));
        merge_tracks_doc(
            &mut page,
            json!({"data":[{"id":"1","type":"tracks","relationships":{"albums":{"data":[{"id":"7","type":"albums"}]}}}],
            "included":[{"id":"7","type":"albums"},{"id":"a1","type":"artworks"}]}),
        );
        let tracks: Vec<_> = page
            .included
            .iter()
            .filter(|r| r["type"] == "tracks")
            .collect();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["relationships"]["albums"]["data"][0]["id"], "7");
        assert_eq!(tracks[0]["relationships"]["artists"]["data"][0]["id"], "9");
        assert_eq!(
            page.included
                .iter()
                .filter(|r| r["type"] == "artworks")
                .count(),
            1
        );
        assert_eq!(
            page.included
                .iter()
                .filter(|r| r["type"] == "albums")
                .count(),
            1
        );
    }

    #[test]
    fn merge_keeps_data_over_links_only_relationship() {
        let mut page = page_from_doc(json!({"data":[{"id":"1","type":"tracks"}],"included":[
            {"id":"1","type":"tracks","relationships":{"artists":{"data":[{"id":"9","type":"artists"}]}}}]}));
        merge_tracks_doc(
            &mut page,
            json!({"data":[{"id":"1","type":"tracks","relationships":{
            "artists":{"links":{"self":"/x"}},
            "albums":{"data":[{"id":"7","type":"albums"}]}}}],
            "included":[{"type":"albums"},{"id":"8"}]}),
        );
        let track = &page.included[0];
        assert_eq!(track["relationships"]["artists"]["data"][0]["id"], "9");
        assert_eq!(track["relationships"]["albums"]["data"][0]["id"], "7");
        assert_eq!(page.included.len(), 1);
    }
}
