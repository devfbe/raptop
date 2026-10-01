//! # 📤 Snapshot Export
//!
//! Writes a [`SystemSnapshot`] to a file: the whole snapshot as JSON, or the
//! process table as CSV.
//!
//! Exports contain every command line on the system, so they are private:
//! the directory is created `0700`, each file `0600`, and files are created
//! with `O_EXCL` — an existing file or a (planted) symlink at the target
//! path is never followed or overwritten.

use std::fmt::Write as _;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::models::{ExportFormat, ProcessSnapshot, SystemSnapshot};

/// Columns of the CSV process export, in order.
const CSV_HEADER: &str = "pid,ppid,user,name,state,cpu_percent,mem_percent,memory_bytes,\
virtual_memory_bytes,swap_bytes,threads,cpu_time_secs,start_time_secs,disk_read_bytes,\
disk_written_bytes,command";

/// How many numbered alternatives to try when the file name is taken.
const MAX_NAME_ATTEMPTS: u32 = 100;

/// ❌ Why an export failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExportError {
    /// The export directory could not be created.
    #[error("cannot create {}: {source}", path.display())]
    CreateDir {
        /// The directory.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The export file could not be created or written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The snapshot could not be serialized.
    #[error("cannot serialize snapshot: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// Write `snapshot` into `dir` as `<stem>.<json|csv>` and return the path.
///
/// If that name is taken, `<stem>-1.<ext>`, `<stem>-2.<ext>`, … are tried.
///
/// # Errors
///
/// Fails when the directory or the file cannot be created or written, or
/// the snapshot cannot be serialized.
///
/// # Examples
///
/// ```
/// use raptop_core::export::write_export;
/// use raptop_core::models::{ExportFormat, SystemSnapshot};
///
/// let dir = std::env::temp_dir().join(format!("raptop-doctest-{}", std::process::id()));
/// let path = write_export(&dir, "snap", ExportFormat::Csv, &SystemSnapshot::default())
///     .expect("export");
/// assert!(path.ends_with("snap.csv"));
/// std::fs::remove_dir_all(&dir).expect("clean up");
/// ```
pub fn write_export(
    dir: &Path,
    stem: &str,
    format: ExportFormat,
    snapshot: &SystemSnapshot,
) -> Result<PathBuf, ExportError> {
    let contents = match format {
        ExportFormat::Json => serde_json::to_string_pretty(snapshot)?,
        ExportFormat::Csv => processes_to_csv(&snapshot.processes),
    };

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|source| ExportError::CreateDir {
            path: dir.to_path_buf(),
            source,
        })?;

    let extension = format.extension();
    for attempt in 0..MAX_NAME_ATTEMPTS {
        let name = if attempt == 0 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{attempt}.{extension}")
        };
        let path = dir.join(name);
        let write_error = |source| ExportError::Write {
            path: path.clone(),
            source,
        };
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(write_error(e)),
        };
        file.write_all(contents.as_bytes()).map_err(write_error)?;
        return Ok(path);
    }
    Err(ExportError::Write {
        path: dir.join(format!("{stem}.{extension}")),
        source: std::io::Error::from(std::io::ErrorKind::AlreadyExists),
    })
}

/// Render the process table as CSV (RFC 4180, with a header row).
///
/// Text fields are quoted when needed. A text field starting with `=`, `+`,
/// `-`, `@`, tab or carriage return gets a leading `'`, so a spreadsheet
/// opening the file shows a process named `=HYPERLINK(…)` instead of
/// evaluating it.
///
/// # Examples
///
/// ```
/// use raptop_core::export::processes_to_csv;
/// use raptop_core::models::ProcessSnapshot;
///
/// let proc = ProcessSnapshot { pid: 42, name: "a,b".to_string(), ..Default::default() };
/// let csv = processes_to_csv(&[proc]);
/// assert!(csv.lines().nth(1).expect("row").starts_with("42,,,\"a,b\","));
/// ```
pub fn processes_to_csv(processes: &[ProcessSnapshot]) -> String {
    let mut out = String::with_capacity(CSV_HEADER.len() + 1 + processes.len() * 128);
    out.push_str(CSV_HEADER);
    out.push('\n');
    for p in processes {
        // Writing to a String cannot fail.
        let _ = writeln!(
            out,
            "{},{},{},{},{},{:.1},{:.1},{},{},{},{},{},{},{},{},{}",
            p.pid,
            p.ppid.map(|ppid| ppid.to_string()).unwrap_or_default(),
            csv_text(&p.user),
            csv_text(&p.name),
            csv_text(&p.state.to_string()),
            p.cpu_percent,
            p.mem_percent,
            p.memory_bytes,
            p.virtual_memory_bytes,
            p.swap_bytes,
            p.thread_count,
            p.cpu_time_secs,
            p.start_time_secs,
            p.disk_read_bytes,
            p.disk_written_bytes,
            csv_text(&p.command),
        );
    }
    out
}

/// Quote and neutralize one CSV text field.
fn csv_text(value: &str) -> String {
    let formula = value.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let value = if formula {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn test_write_export_json_is_private() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("exports");
        let path = write_export(&dir, "snap", ExportFormat::Json, &SystemSnapshot::default())
            .expect("export");
        assert_eq!(path, dir.join("snap.json"));
        assert_eq!(mode(&path), 0o600, "file must be private");
        assert_eq!(mode(&dir), 0o700, "created directory must be private");
        let json = std::fs::read_to_string(&path).expect("read");
        serde_json::from_str::<serde_json::Value>(&json).expect("valid JSON");
    }

    #[test]
    fn test_write_export_csv_has_header_and_rows() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let snapshot = SystemSnapshot {
            processes: vec![ProcessSnapshot {
                pid: 7,
                name: "init".to_string(),
                ..Default::default()
            }],
            ..SystemSnapshot::default()
        };
        let path = write_export(tmp.path(), "snap", ExportFormat::Csv, &snapshot).expect("export");
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("csv"));
        let csv = std::fs::read_to_string(&path).expect("read");
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some(CSV_HEADER));
        assert!(lines.next().expect("row").starts_with("7,,,init,"));
    }

    #[test]
    fn test_write_export_never_overwrites_or_follows_symlinks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let victim = tmp.path().join("victim");
        std::fs::write(&victim, "keep me").expect("write");
        std::os::unix::fs::symlink(&victim, tmp.path().join("snap.json")).expect("symlink");

        let path = write_export(
            tmp.path(),
            "snap",
            ExportFormat::Json,
            &SystemSnapshot::default(),
        )
        .expect("export");
        assert_eq!(path, tmp.path().join("snap-1.json"));
        assert_eq!(std::fs::read_to_string(&victim).expect("read"), "keep me");
    }

    #[test]
    fn test_csv_quotes_special_characters() {
        assert_eq!(csv_text("plain"), "plain");
        assert_eq!(csv_text("a,b"), "\"a,b\"");
        assert_eq!(csv_text("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_text("two\nlines"), "\"two\nlines\"");
    }

    #[test]
    fn test_csv_neutralizes_spreadsheet_formulas() {
        assert_eq!(csv_text("=1+1"), "'=1+1");
        assert_eq!(csv_text("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_text("-rf"), "'-rf");
        assert_eq!(csv_text("=a,b"), "\"'=a,b\"");
    }
}
