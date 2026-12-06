use std::fmt;

/// Failure to read configuration or the database.
#[derive(Debug)]
pub enum Error {
    /// A setting or fixture step cannot be used. The message says which.
    Message(String),
    /// The driver rejected a connection or a query.
    Database(Box<sqlx::Error>),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Message(message) => formatter.write_str(message),
            Error::Database(err) => write!(formatter, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Message(_) => None,
            Error::Database(err) => Some(err),
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(err: sqlx::Error) -> Self {
        Error::Database(Box::new(err))
    }
}
