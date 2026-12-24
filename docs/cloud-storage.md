# Cloud storage (S3-compatible) — rf-cloud

Adds object-storage connections to rustyfiles through one SigV4 client
(`crates/rf-cloud`). Supported today:

| Provider | Endpoint | Region | Addressing | Keys |
|---|---|---|---|---|
| AWS S3 | derived `https://s3.<region>.amazonaws.com` | bucket region | virtual-host | IAM access key |
| Cloudflare R2 | `https://<account-id>.r2.cloudflarestorage.com` | `auto` | path-style | R2 API token key pair |
| MinIO / self-hosted S3 | your server, e.g. `http://192.168.1.10:9000` | `us-east-1` (or site region) | path-style | MinIO access/secret key |
| Google Cloud Storage | `https://storage.googleapis.com` | `auto` | path-style | HMAC keys (Cloud Storage → Settings → Interoperability) |
| Other S3-compatible | custom endpoint | per provider | configurable | per provider |

**Not yet:** Google Drive / OneDrive / Dropbox (OAuth) — planned as a later
phase behind the same profile list; they are not S3 and need their own
auth flow. Do not claim Drive support until that lands.

## Configuration

Profiles live in a TOML file outside the repo (e.g. next to rustyfiles'
settings). **Secrets are never stored in the file** — a profile only names
the environment variables that hold the keys:

```toml
[[profile]]
name = "aws-main"
provider = "aws"
region = "ap-southeast-1"
bucket = "my-bucket"
# access_key_env / secret_key_env default to AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY

[[profile]]
name = "r2"
provider = "cloudflare-r2"
endpoint = "https://<account-id>.r2.cloudflarestorage.com"
bucket = "my-r2-bucket"
access_key_env = "R2_ACCESS_KEY_ID"
secret_key_env = "R2_SECRET_ACCESS_KEY"

[[profile]]
name = "home-minio"
provider = "minio"
endpoint = "http://192.168.1.10:9000"
bucket = "files"
access_key_env = "MINIO_ACCESS_KEY"
secret_key_env = "MINIO_SECRET_KEY"

[[profile]]
name = "gcs"
provider = "gcs"
bucket = "my-gcs-bucket"
access_key_env = "GCS_HMAC_ACCESS_KEY"
secret_key_env = "GCS_HMAC_SECRET"
```

Then set the variables in the environment (or the OS credential store
integration, once wired) and restart the app.

## Operations

List buckets; list objects by prefix with continuation-token pagination
(and delimiter/common-prefixes for folder view); head/stat; download;
upload (multipart, 8 MiB parts, above 16 MiB, abort on failure); delete;
copy/move within or across buckets; presigned GET/PUT URLs (max 7 days).

All calls are blocking IO and must run off the UI thread —
`rf_cloud::spawn_job` is provided for that.

## Smoke test without the UI

```sh
cargo run -p rf-cloud --example rf_cloud_cli -- cloud.toml home-minio buckets
cargo run -p rf-cloud --example rf_cloud_cli -- cloud.toml home-minio ls
cargo run -p rf-cloud --example rf_cloud_cli -- cloud.toml r2 put ./file.txt dir/file.txt
cargo run -p rf-cloud --example rf_cloud_cli -- cloud.toml aws-main presign dir/file.txt
```

## Limits

- GCS uses the XML API S3-interoperability path (HMAC). It is partial
  compatibility: test the operations you rely on against your bucket.
- No resumable uploads across app restarts yet; multipart abort cleans up
  on failure within a session.
- No bucket creation/deletion or ACL/policy management yet.
