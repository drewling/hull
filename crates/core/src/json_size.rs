use serde::Serialize;
use std::io::{self, ErrorKind, Write};

/// Checks JSON size without building a serialized buffer.
///
/// Serialization stops at the first write that would exceed `max_bytes`.
///
/// # Errors
/// Returns an error if the value's serializer fails for a reason other than the size limit.
pub fn serialized_json_fits<T>(value: &T, max_bytes: usize) -> Result<bool, serde_json::Error>
where
    T: Serialize + ?Sized,
{
    let mut writer = SizeLimitedWriter {
        bytes: 0,
        limit: max_bytes,
        exceeded: false,
    };
    let result = {
        let mut serializer = serde_json::Serializer::new(&mut writer);
        value.serialize(&mut serializer)
    };
    match result {
        Ok(()) => Ok(true),
        Err(_) if writer.exceeded => Ok(false),
        Err(error) => Err(error),
    }
}

struct SizeLimitedWriter {
    bytes: usize,
    limit: usize,
    exceeded: bool,
}

impl Write for SizeLimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes) {
            self.exceeded = true;
            return Err(io::Error::new(
                ErrorKind::WriteZero,
                "JSON size limit exceeded",
            ));
        }
        self.bytes += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::serialized_json_fits;

    #[test]
    fn json_size_limit_counts_escaping_and_utf8_bytes() {
        let value = ("é\\\"\n", &["λ", "🧭"]);
        let serialized = serde_json::to_vec(&value).unwrap();
        assert!(serialized_json_fits(&value, serialized.len()).unwrap());
        assert!(!serialized_json_fits(&value, serialized.len() - 1).unwrap());
    }
}
