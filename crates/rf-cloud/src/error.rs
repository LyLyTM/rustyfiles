use std::fmt;

#[derive(Debug)]
pub enum Error {
    Config(String),
    MissingCredential { env_var: String },
    InvalidUrl(String),
    Http { status: u16, code: String, message: String, request_id: Option<String> },
    Transport(String),
    Io(std::io::Error),
    Xml(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Config(m) => write!(f, "config error: {m}"),
            Error::MissingCredential { env_var } => {
                write!(f, "credential environment variable {env_var} is not set")
            }
            Error::InvalidUrl(m) => write!(f, "invalid url: {m}"),
            Error::Http { status, code, message, request_id } => {
                write!(f, "S3 error HTTP {status} {code}: {message}")?;
                if let Some(id) = request_id { write!(f, " (request id {id})")?; }
                Ok(())
            }
            Error::Transport(m) => write!(f, "transport error: {m}"),
            Error::Io(e) => write!(f, "io error: {e}"),
            Error::Xml(m) => write!(f, "xml parse error: {m}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self { Error::Io(e) }
}
pub type Result<T> = std::result::Result<T, Error>;
