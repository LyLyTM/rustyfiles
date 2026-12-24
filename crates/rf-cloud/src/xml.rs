//! Minimal XML extraction for S3 responses (no external parser needed:
//! S3 XML is flat and predictable; entities are unescaped properly).

pub fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Text of the first `<tag>...</tag>` (namespace prefixes tolerated).
pub fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if let Some(start) = xml.find(&open) {
        let rest = &xml[start + open.len()..];
        if let Some(end) = rest.find(&close) {
            return Some(unescape(rest[..end].trim()));
        }
    }
    // namespaced variant <ns:tag>
    let needle = format!(":{tag}>");
    if let Some(start) = xml.find(&needle) {
        let rest = &xml[start + needle.len()..];
        let close_ns = format!(":{tag}>");
        if let Some(end) = rest.find(&format!("</{}", "")) {
            let _ = close_ns;
            let _ = end;
        }
        if let Some(end) = rest.find("</") {
            return Some(unescape(rest[..end].trim()));
        }
    }
    None
}

/// All `<tag>...</tag>` blocks.
pub fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        match after.find(&close) {
            Some(end) => {
                out.push(&after[..end]);
                rest = &after[end + close.len()..];
            }
            None => break,
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectEntry {
    pub key: String,
    pub size: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub storage_class: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ListPage {
    pub objects: Vec<ObjectEntry>,
    pub common_prefixes: Vec<String>,
    pub is_truncated: bool,
    pub next_continuation_token: Option<String>,
}

pub fn parse_list_objects(xml: &str) -> ListPage {
    let mut page = ListPage {
        is_truncated: tag_text(xml, "IsTruncated").as_deref() == Some("true"),
        next_continuation_token: tag_text(xml, "NextContinuationToken"),
        ..Default::default()
    };
    for b in blocks(xml, "Contents") {
        if let Some(key) = tag_text(b, "Key") {
            page.objects.push(ObjectEntry {
                key,
                size: tag_text(b, "Size").and_then(|s| s.parse().ok()).unwrap_or(0),
                etag: tag_text(b, "ETag").map(|e| e.trim_matches('"').to_string()),
                last_modified: tag_text(b, "LastModified"),
                storage_class: tag_text(b, "StorageClass"),
            });
        }
    }
    for b in blocks(xml, "CommonPrefixes") {
        if let Some(p) = tag_text(b, "Prefix") {
            page.common_prefixes.push(p);
        }
    }
    page
}

pub fn parse_list_buckets(xml: &str) -> Vec<String> {
    blocks(xml, "Bucket")
        .iter()
        .filter_map(|b| tag_text(b, "Name"))
        .collect()
}

#[derive(Debug, Clone)]
pub struct S3ErrorBody {
    pub code: String,
    pub message: String,
    pub request_id: Option<String>,
}

pub fn parse_error(xml: &str) -> Option<S3ErrorBody> {
    Some(S3ErrorBody {
        code: tag_text(xml, "Code")?,
        message: tag_text(xml, "Message").unwrap_or_default(),
        request_id: tag_text(xml, "RequestId").or_else(|| tag_text(xml, "RequestID")),
    })
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    const LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
<Name>b</Name><Prefix>docs/</Prefix><IsTruncated>true</IsTruncated>
<NextContinuationToken>tok&amp;1</NextContinuationToken>
<Contents><Key>docs/a &amp; b.txt</Key><Size>123</Size><ETag>"abc"</ETag>
<LastModified>2026-12-24T00:00:00.000Z</LastModified><StorageClass>STANDARD</StorageClass></Contents>
<Contents><Key>docs/c.pdf</Key><Size>0</Size></Contents>
<CommonPrefixes><Prefix>docs/sub/</Prefix></CommonPrefixes>
</ListBucketResult>"#;
    #[test]
    fn list_objects() {
        let p = parse_list_objects(LIST);
        assert!(p.is_truncated);
        assert_eq!(p.next_continuation_token.as_deref(), Some("tok&1"));
        assert_eq!(p.objects.len(), 2);
        assert_eq!(p.objects[0].key, "docs/a & b.txt");
        assert_eq!(p.objects[0].size, 123);
        assert_eq!(p.objects[0].etag.as_deref(), Some("abc"));
        assert_eq!(p.common_prefixes, vec!["docs/sub/"]);
    }
    #[test]
    fn buckets_and_error() {
        let xml = "<ListAllMyBucketsResult><Buckets><Bucket><Name>one</Name></Bucket><Bucket><Name>two</Name></Bucket></Buckets></ListAllMyBucketsResult>";
        assert_eq!(parse_list_buckets(xml), vec!["one", "two"]);
        let err = parse_error("<Error><Code>NoSuchKey</Code><Message>nope</Message><RequestId>R1</RequestId></Error>").unwrap();
        assert_eq!(err.code, "NoSuchKey");
        assert_eq!(err.request_id.as_deref(), Some("R1"));
    }
}
