//! AWS Signature Version 4 signing (header auth + presigned URLs).
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

pub const EMPTY_SHA256: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex(&h.finalize())
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn hmac(key: &[u8], msg: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    m.update(msg.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// RFC 3986 URI encoding as required by SigV4. `/` kept when `keep_slash`.
pub fn uri_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn canonical_query(pairs: &[(String, String)]) -> String {
    let mut enc: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (uri_encode(k, false), uri_encode(v, false)))
        .collect();
    enc.sort();
    enc.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// Headers: (lowercase name, trimmed value). Returns (canonical headers, signed list).
pub fn canonical_headers(headers: &[(String, String)]) -> (String, String) {
    let mut hs: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    hs.sort();
    let canon = hs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect::<String>();
    let signed = hs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    (canon, signed)
}

pub fn canonical_request(
    method: &str,
    canonical_uri: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_hash: &str,
) -> (String, String) {
    let (canon_headers, signed) = canonical_headers(headers);
    let req = format!(
        "{method}\n{canonical_uri}\n{}\n{canon_headers}\n{signed}\n{payload_hash}",
        canonical_query(query)
    );
    (req, signed)
}

pub fn signing_key(secret: &str, date_stamp: &str, region: &str, service: &str) -> Vec<u8> {
    let k = hmac(format!("AWS4{secret}").as_bytes(), date_stamp);
    let k = hmac(&k, region);
    let k = hmac(&k, service);
    hmac(&k, "aws4_request")
}

pub struct SignParams<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    pub amz_date: &'a str, // 20150830T123600Z
}

impl SignParams<'_> {
    pub fn date_stamp(&self) -> &str { &self.amz_date[..8] }
    pub fn scope(&self) -> String {
        format!("{}/{}/{}/aws4_request", self.date_stamp(), self.region, self.service)
    }
    pub fn signature(&self, canonical_req: &str) -> String {
        let sts = format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            self.amz_date,
            self.scope(),
            sha256_hex(canonical_req.as_bytes())
        );
        hex(&hmac(
            &signing_key(self.secret_key, self.date_stamp(), self.region, self.service),
            &sts,
        ))
    }
    pub fn authorization(&self, canonical_req: &str, signed_headers: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.access_key,
            self.scope(),
            signed_headers,
            self.signature(canonical_req)
        )
    }
}

/// Current UTC time formatted for SigV4: (amz_date, date_stamp).
pub fn now_amz() -> String {
    let now = time::OffsetDateTime::now_utc();
    let fmt = time::macros::format_description!("[year][month][day]T[hour][minute][second]Z");
    now.format(&fmt).expect("format date")
}

#[cfg(test)]
mod tests {
    use super::*;
    /// AWS documented SigV4 example (IAM ListUsers).
    #[test]
    fn aws_documented_vector() {
        let headers = vec![
            ("content-type".into(), "application/x-www-form-urlencoded; charset=utf-8".into()),
            ("host".into(), "iam.amazonaws.com".into()),
            ("x-amz-date".into(), "20150830T123600Z".into()),
        ];
        let query = vec![
            ("Action".into(), "ListUsers".into()),
            ("Version".into(), "2010-05-08".into()),
        ];
        let (canon, signed) = canonical_request("GET", "/", &query, &headers, EMPTY_SHA256);
        assert_eq!(
            sha256_hex(canon.as_bytes()),
            "f536975d06c0309214f805bb90ccff089219ecd68b2577efef23edd43b7e1a59"
        );
        let p = SignParams {
            access_key: "AKIDEXAMPLE",
            secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            region: "us-east-1",
            service: "iam",
            amz_date: "20150830T123600Z",
        };
        assert_eq!(
            p.signature(&canon),
            "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
        assert_eq!(signed, "content-type;host;x-amz-date");
    }
    #[test]
    fn encoding() {
        assert_eq!(uri_encode("a b/c+d", true), "a%20b/c%2Bd");
        assert_eq!(uri_encode("a/b", false), "a%2Fb");
        assert_eq!(uri_encode("~ok-_.", false), "~ok-_.");
    }
}
