//! Blocking S3 client. Every call is plain blocking IO — the UI layer must
//! run it off the UI thread (see `crate::spawn_job`), matching rustyfiles'
//! "window never waits on the disk" rule.
use crate::error::{Error, Result};
use crate::profile::{Credentials, Profile};
use crate::sigv4::{self, SignParams, UNSIGNED_PAYLOAD};
use crate::xml::{self, ListPage};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

pub const MULTIPART_THRESHOLD: u64 = 16 * 1024 * 1024;
pub const PART_SIZE: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct HeadObject {
    pub size: u64,
    pub etag: Option<String>,
    pub content_type: Option<String>,
    pub last_modified: Option<String>,
}

pub struct Client {
    profile: Profile,
    cred: Credentials,
    agent: ureq::Agent,
}

struct Target {
    url: String,          // full URL without query
    host: String,
    canonical_uri: String,
}

impl Client {
    pub fn new(profile: Profile) -> Result<Self> {
        let cred = profile.credentials()?;
        Ok(Self::with_credentials(profile, cred))
    }
    pub fn with_credentials(profile: Profile, cred: Credentials) -> Self {
        // Same ureq major as rf-app, so the workspace carries one HTTP stack.
        // Status codes are handled here because S3 errors carry an XML body.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into();
        Client { profile, cred, agent }
    }
    pub fn profile(&self) -> &Profile { &self.profile }

    fn bucket_or_default<'a>(&'a self, bucket: Option<&'a str>) -> Result<&'a str> {
        bucket.or(self.profile.bucket.as_deref()).ok_or_else(|| {
            Error::Config(format!("profile '{}' has no bucket; pass one explicitly", self.profile.name))
        })
    }

    fn target(&self, bucket: Option<&str>, key: Option<&str>) -> Result<Target> {
        let endpoint = self.profile.endpoint()?;
        let (scheme, rest) = endpoint
            .split_once("://")
            .ok_or_else(|| Error::InvalidUrl(endpoint.clone()))?;
        let (hostport, base_path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let mut host = hostport.to_string();
        let mut path = base_path.trim_end_matches('/').to_string();
        if let Some(b) = bucket {
            if self.profile.path_style() {
                path.push('/');
                path.push_str(&sigv4::uri_encode(b, false));
            } else {
                host = format!("{b}.{hostport}");
            }
        }
        if let Some(k) = key {
            path.push('/');
            path.push_str(&sigv4::uri_encode(k, true));
        }
        if path.is_empty() { path.push('/'); }
        Ok(Target {
            url: format!("{scheme}://{host}{path}"),
            host,
            canonical_uri: path,
        })
    }

    /// Sign and send. `body` is hashed for SigV4 unless `unsigned_payload`.
    fn send(
        &self,
        method: &str,
        bucket: Option<&str>,
        key: Option<&str>,
        query: &[(String, String)],
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let t = self.target(bucket, key)?;
        let amz_date = sigv4::now_amz();
        let payload_hash = match body {
            Some(b) => sigv4::sha256_hex(b),
            None => sigv4::EMPTY_SHA256.to_string(),
        };
        let mut headers: Vec<(String, String)> = vec![
            ("host".into(), t.host.clone()),
            ("x-amz-content-sha256".into(), payload_hash.clone()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        if let Some(tok) = &self.cred.session_token {
            headers.push(("x-amz-security-token".into(), tok.clone()));
        }
        headers.extend(extra_headers.iter().cloned());
        let (canon, signed) =
            sigv4::canonical_request(method, &t.canonical_uri, query, &headers, &payload_hash);
        let params = SignParams {
            access_key: &self.cred.access_key,
            secret_key: &self.cred.secret_key,
            region: self.profile.region(),
            service: "s3",
            amz_date: &amz_date,
        };
        let auth = params.authorization(&canon, &signed);
        let qs = sigv4::canonical_query(query);
        let url = if qs.is_empty() { t.url.clone() } else { format!("{}?{qs}", t.url) };
        let mut builder = ureq::http::Request::builder()
            .method(method)
            .uri(&url)
            .header("Authorization", &auth);
        for (k, v) in &headers {
            if k != "host" { builder = builder.header(k, v); }
        }
        let request = builder
            .body(body.map(|b| b.to_vec()).unwrap_or_default())
            .map_err(|e| Error::Transport(e.to_string()))?;
        let resp = self.agent.run(request);
        match resp {
            Ok(r) if r.status().is_success() => Ok(r),
            Ok(r) => {
                let status = r.status().as_u16();
                let text = r.into_body().read_to_string().unwrap_or_default();
                match xml::parse_error(&text) {
                    Some(e) => Err(Error::Http {
                        status,
                        code: e.code,
                        message: e.message,
                        request_id: e.request_id,
                    }),
                    None => Err(Error::Http {
                        status,
                        code: "Unknown".into(),
                        message: text.chars().take(300).collect(),
                        request_id: None,
                    }),
                }
            }
            Err(e) => Err(Error::Transport(e.to_string())),
        }
    }

    fn send_text(
        &self,
        method: &str,
        bucket: Option<&str>,
        key: Option<&str>,
        query: &[(String, String)],
        extra: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<String> {
        let r = self.send(method, bucket, key, query, extra, body)?;
        r.into_body().read_to_string().map_err(|e| Error::Transport(e.to_string()))
    }

    pub fn list_buckets(&self) -> Result<Vec<String>> {
        let text = self.send_text("GET", None, None, &[], &[], None)?;
        Ok(xml::parse_list_buckets(&text))
    }

    /// One page of ListObjectsV2. Pass `continuation` from the previous page.
    pub fn list_objects_page(
        &self,
        bucket: Option<&str>,
        prefix: &str,
        delimiter: Option<&str>,
        continuation: Option<&str>,
        max_keys: u32,
    ) -> Result<ListPage> {
        let b = self.bucket_or_default(bucket)?;
        let mut q = vec![
            ("list-type".into(), "2".into()),
            ("max-keys".into(), max_keys.to_string()),
        ];
        if !prefix.is_empty() { q.push(("prefix".into(), prefix.into())); }
        if let Some(d) = delimiter { q.push(("delimiter".into(), d.into())); }
        if let Some(c) = continuation { q.push(("continuation-token".into(), c.into())); }
        let text = self.send_text("GET", Some(b), None, &q, &[], None)?;
        Ok(xml::parse_list_objects(&text))
    }

    /// All objects under a prefix, following continuation tokens.
    pub fn list_all(&self, bucket: Option<&str>, prefix: &str) -> Result<Vec<xml::ObjectEntry>> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = self.list_objects_page(bucket, prefix, None, token.as_deref(), 1000)?;
            out.extend(page.objects);
            if page.is_truncated {
                token = page.next_continuation_token;
                if token.is_none() { break; }
            } else {
                break;
            }
        }
        Ok(out)
    }

    pub fn head_object(&self, bucket: Option<&str>, key: &str) -> Result<HeadObject> {
        let b = self.bucket_or_default(bucket)?;
        let r = self.send("HEAD", Some(b), Some(key), &[], &[], None)?;
        Ok(HeadObject {
            size: r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0),
            etag: r.headers().get("etag").and_then(|e| e.to_str().ok()).map(|e| e.trim_matches('"').to_string()),
            content_type: r.headers().get("content-type").and_then(|s| s.to_str().ok()).map(|s| s.to_string()),
            last_modified: r.headers().get("last-modified").and_then(|s| s.to_str().ok()).map(|s| s.to_string()),
        })
    }

    pub fn get_object<W: Write>(&self, bucket: Option<&str>, key: &str, out: &mut W) -> Result<u64> {
        let b = self.bucket_or_default(bucket)?;
        let r = self.send("GET", Some(b), Some(key), &[], &[], None)?;
        let mut reader = r.into_body().into_reader();
        Ok(std::io::copy(&mut reader, out)?)
    }

    pub fn download_file(&self, bucket: Option<&str>, key: &str, dest: &Path) -> Result<u64> {
        let mut f = std::fs::File::create(dest)?;
        self.get_object(bucket, key, &mut f)
    }

    pub fn put_object(&self, bucket: Option<&str>, key: &str, data: &[u8], content_type: Option<&str>) -> Result<Option<String>> {
        let b = self.bucket_or_default(bucket)?;
        let mut extra = Vec::new();
        if let Some(ct) = content_type {
            extra.push(("content-type".into(), ct.into()));
        }
        let r = self.send("PUT", Some(b), Some(key), &[], &extra, Some(data))?;
        Ok(r.headers().get("etag").and_then(|e| e.to_str().ok()).map(|e| e.trim_matches('"').to_string()))
    }

    /// Upload a file; uses multipart above MULTIPART_THRESHOLD.
    pub fn upload_file(&self, bucket: Option<&str>, key: &str, src: &Path) -> Result<()> {
        let b = self.bucket_or_default(bucket)?.to_string();
        let size = std::fs::metadata(src)?.len();
        if size <= MULTIPART_THRESHOLD {
            let data = std::fs::read(src)?;
            self.put_object(Some(&b), key, &data, None)?;
            return Ok(());
        }
        self.upload_multipart(&b, key, src, size)
    }

    fn upload_multipart(&self, bucket: &str, key: &str, src: &Path, size: u64) -> Result<()> {
        let text = self.send_text(
            "POST",
            Some(bucket),
            Some(key),
            &[("uploads".into(), String::new())],
            &[],
            None,
        )?;
        let upload_id = xml::tag_text(&text, "UploadId")
            .ok_or_else(|| Error::Xml("missing UploadId".into()))?;
        let result = (|| -> Result<Vec<(u32, String)>> {
            let mut file = std::fs::File::open(src)?;
            let mut parts = Vec::new();
            let mut remaining = size;
            let mut part_no: u32 = 1;
            while remaining > 0 {
                let take = PART_SIZE.min(remaining) as usize;
                let mut buf = vec![0u8; take];
                file.read_exact(&mut buf)?;
                let r = self.send(
                    "PUT",
                    Some(bucket),
                    Some(key),
                    &[
                        ("partNumber".into(), part_no.to_string()),
                        ("uploadId".into(), upload_id.clone()),
                    ],
                    &[],
                    Some(&buf),
                )?;
                let etag = r
                    .headers()
                    .get("etag")
                    .and_then(|e| e.to_str().ok())
                    .map(|e| e.to_string())
                    .ok_or_else(|| Error::Xml("missing part ETag".into()))?;
                parts.push((part_no, etag));
                remaining -= take as u64;
                part_no += 1;
            }
            Ok(parts)
        })();
        match result {
            Ok(parts) => {
                let mut body = String::from("<CompleteMultipartUpload>");
                for (n, etag) in &parts {
                    body.push_str(&format!(
                        "<Part><PartNumber>{n}</PartNumber><ETag>{}</ETag></Part>",
                        xml::escape(etag)
                    ));
                }
                body.push_str("</CompleteMultipartUpload>");
                let text = self.send_text(
                    "POST",
                    Some(bucket),
                    Some(key),
                    &[("uploadId".into(), upload_id)],
                    &[("content-type".into(), "application/xml".into())],
                    Some(body.as_bytes()),
                )?;
                // S3 can return 200 with an embedded <Error>.
                if let Some(e) = xml::parse_error(&text) {
                    return Err(Error::Http { status: 200, code: e.code, message: e.message, request_id: e.request_id });
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.send(
                    "DELETE",
                    Some(bucket),
                    Some(key),
                    &[("uploadId".into(), upload_id)],
                    &[],
                    None,
                );
                Err(e)
            }
        }
    }

    pub fn delete_object(&self, bucket: Option<&str>, key: &str) -> Result<()> {
        let b = self.bucket_or_default(bucket)?;
        self.send("DELETE", Some(b), Some(key), &[], &[], None)?;
        Ok(())
    }

    pub fn copy_object(
        &self,
        src_bucket: Option<&str>,
        src_key: &str,
        dst_bucket: Option<&str>,
        dst_key: &str,
    ) -> Result<()> {
        let sb = self.bucket_or_default(src_bucket)?;
        let db = self.bucket_or_default(dst_bucket)?;
        let copy_source = format!("/{}/{}", sigv4::uri_encode(sb, false), sigv4::uri_encode(src_key, true));
        self.send(
            "PUT",
            Some(db),
            Some(dst_key),
            &[],
            &[("x-amz-copy-source".into(), copy_source)],
            None,
        )?;
        Ok(())
    }

    pub fn move_object(
        &self,
        src_bucket: Option<&str>,
        src_key: &str,
        dst_bucket: Option<&str>,
        dst_key: &str,
    ) -> Result<()> {
        self.copy_object(src_bucket, src_key, dst_bucket, dst_key)?;
        self.delete_object(src_bucket, src_key)
    }

    /// Presigned URL (query-string SigV4). `expires_secs` clamped to 7 days.
    pub fn presign(&self, method: &str, bucket: Option<&str>, key: &str, expires_secs: u64) -> Result<String> {
        let b = self.bucket_or_default(bucket)?;
        let t = self.target(Some(b), Some(key))?;
        let amz_date = sigv4::now_amz();
        let params = SignParams {
            access_key: &self.cred.access_key,
            secret_key: &self.cred.secret_key,
            region: self.profile.region(),
            service: "s3",
            amz_date: &amz_date,
        };
        let expires = expires_secs.min(7 * 24 * 3600).max(1);
        let mut q: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()),
            ("X-Amz-Credential".into(), format!("{}/{}", self.cred.access_key, params.scope())),
            ("X-Amz-Date".into(), amz_date.clone()),
            ("X-Amz-Expires".into(), expires.to_string()),
            ("X-Amz-SignedHeaders".into(), "host".into()),
        ];
        if let Some(tok) = &self.cred.session_token {
            q.push(("X-Amz-Security-Token".into(), tok.clone()));
        }
        let headers = vec![("host".into(), t.host.clone())];
        let (canon, _) = sigv4::canonical_request(method, &t.canonical_uri, &q, &headers, UNSIGNED_PAYLOAD);
        let signature = params.signature(&canon);
        Ok(format!(
            "{}?{}&X-Amz-Signature={}",
            t.url,
            sigv4::canonical_query(&q),
            signature
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Provider;
    fn profile(endpoint: &str) -> Profile {
        Profile {
            name: "test".into(),
            provider: Provider::Custom,
            endpoint: Some(endpoint.into()),
            region: Some("us-east-1".into()),
            bucket: Some("bkt".into()),
            path_style: Some(true),
            access_key_env: "X".into(),
            secret_key_env: "Y".into(),
            session_token_env: None,
        }
    }
    fn client() -> Client {
        Client::with_credentials(
            profile("https://s3.example.com"),
            Credentials { access_key: "AK".into(), secret_key: "SK".into(), session_token: None },
        )
    }
    #[test]
    fn path_style_target() {
        let t = client().target(Some("bkt"), Some("a b/c.txt")).unwrap();
        assert_eq!(t.url, "https://s3.example.com/bkt/a%20b/c.txt");
        assert_eq!(t.host, "s3.example.com");
    }
    #[test]
    fn presign_shape() {
        let url = client().presign("GET", None, "dir/file.txt", 3600).unwrap();
        assert!(url.starts_with("https://s3.example.com/bkt/dir/file.txt?"), "{url}");
        assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(url.contains("X-Amz-Expires=3600"));
        assert!(url.contains("X-Amz-Signature="));
        assert!(!url.contains("SK"));
    }
}
