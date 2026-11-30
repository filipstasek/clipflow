use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("FFmpeg is missing and could not be downloaded. Check the internet connection, or install FFmpeg and set its path in Settings.")]
    FfmpegNotFound,
    #[error("Media error: {0}")]
    Media(String),
    #[error("Model error: {0}")]
    Model(String),
    #[error("Inference error: {0}")]
    Inference(String),
    #[error("GPU backend failed: {0}")]
    Gpu(String),
    #[error("Download error: {0}")]
    Download(String),
    #[error("Export error: {0}")]
    Export(String),
    #[error("Invalid input: {0}")]
    Invalid(String),
    /// Live link to Resolve / Premiere; the message is shown as is.
    #[error("{0}")]
    Editor(String),
    #[error("Cancelled")]
    Cancelled,
    #[error("Not available in this build: {0}")]
    Unsupported(String),
}

impl CoreError {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, CoreError::Cancelled)
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
