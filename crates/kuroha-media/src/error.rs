use std::fmt;

/// Errors shared by the ported archive, image, GPU and service modules. Messages stay human
/// readable because they surface in the GPUI UI and the host JSON protocol.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Zip(zip::result::ZipError),
    SevenZ(String),
    Tar(String),
    Image(image::ImageError),
    Zune(String),
    Resize(String),
    Corrupt(String),
    NotFound(String),
    UnknownHandle(i64),
    Unsupported(String),
    Discord(String),
    Keyring(String),
    Watch(String),
    Gpu(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Zip(error) => write!(f, "invalid ZIP archive: {error}"),
            Self::SevenZ(details) => write!(f, "invalid 7z archive: {details}"),
            Self::Tar(details) => write!(f, "invalid TAR archive: {details}"),
            Self::Image(error) => write!(f, "cannot decode image: {error}"),
            Self::Zune(details) => write!(f, "cannot decode image: {details}"),
            Self::Resize(details) => write!(f, "cannot resize image: {details}"),
            Self::Corrupt(details) => write!(f, "corrupt archive: {details}"),
            Self::NotFound(name) => write!(f, "archive entry not found: {name}"),
            Self::UnknownHandle(handle) => write!(f, "unknown archive handle: {handle}"),
            Self::Unsupported(details) => write!(f, "unsupported: {details}"),
            Self::Discord(details) => write!(f, "Discord RPC failed: {details}"),
            Self::Keyring(details) => write!(f, "OS keyring failed: {details}"),
            Self::Watch(details) => write!(f, "library watcher failed: {details}"),
            Self::Gpu(details) => write!(f, "GPU upscaling failed: {details}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Zip(error) => Some(error),
            Self::Image(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(value: zip::result::ZipError) -> Self {
        Self::Zip(value)
    }
}

impl From<image::ImageError> for Error {
    fn from(value: image::ImageError) -> Self {
        Self::Image(value)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
