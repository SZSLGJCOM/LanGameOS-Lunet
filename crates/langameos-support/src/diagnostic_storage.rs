use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::diagnostic_log::DiagnosticLogCategory;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const FILE_NAMES: [&str; 3] = ["application.log", "startup.jsonl", "crash.jsonl"];

pub(crate) struct LogFiles {
    files: [RotatingLog; 3],
}

impl LogFiles {
    pub(crate) fn sync(&self, category: DiagnosticLogCategory) -> io::Result<()> {
        self.files[category.index()]
            .file
            .as_ref()
            .ok_or_else(|| io::Error::other("diagnostic file unavailable"))?
            .sync_data()
    }
    pub(crate) fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let directory = root.join("logs");
        fs::create_dir_all(&directory)?;
        let metadata = fs::symlink_metadata(&directory)?;
        let canonical = directory.canonicalize()?;
        if !metadata.is_dir() || is_link(&metadata) || !canonical.starts_with(&root) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "diagnostic directory is outside app-data",
            ));
        }
        Ok(Self {
            files: [
                RotatingLog::open(&canonical, FILE_NAMES[0])?,
                RotatingLog::open(&canonical, FILE_NAMES[1])?,
                RotatingLog::open(&canonical, FILE_NAMES[2])?,
            ],
        })
    }

    pub(crate) fn append(
        &mut self,
        category: DiagnosticLogCategory,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.files[category.index()].append(bytes)
    }
}

struct RotatingLog {
    directory: PathBuf,
    name: &'static str,
    file: Option<File>,
    length: u64,
}

impl RotatingLog {
    fn open(directory: &Path, name: &'static str) -> io::Result<Self> {
        for generation in 0..=2 {
            check_file(directory, &generation_path(directory, name, generation))?;
        }
        let file = open_append(&directory.join(name))?;
        let length = file.metadata()?.len();
        Ok(Self {
            directory: directory.to_path_buf(),
            name,
            file: Some(file),
            length,
        })
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.length.saturating_add(bytes.len() as u64) > MAX_FILE_BYTES {
            self.rotate()?;
        }
        if self.file.is_none() {
            check_file(&self.directory, &self.directory.join(self.name))?;
            self.file = Some(open_append(&self.directory.join(self.name))?);
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("diagnostic log file unavailable"))?;
        file.write_all(bytes)?;
        self.length += bytes.len() as u64;
        // Each event is a complete line before the next event, including probe-begin records.
        // flush does not promise survival of power loss, driver failure or process termination.
        file.flush()
    }

    fn rotate(&mut self) -> io::Result<()> {
        let paths = [
            generation_path(&self.directory, self.name, 0),
            generation_path(&self.directory, self.name, 1),
            generation_path(&self.directory, self.name, 2),
        ];
        for path in &paths {
            check_file(&self.directory, path)?;
        }
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        remove_existing(&paths[2])?;
        rename_existing(&paths[1], &paths[2])?;
        rename_existing(&paths[0], &paths[1])?;
        self.file = Some(open_append(&paths[0])?);
        self.length = 0;
        Ok(())
    }
}

fn generation_path(directory: &Path, name: &str, generation: usize) -> PathBuf {
    directory.join(if generation == 0 {
        name.to_owned()
    } else {
        format!("{name}.{generation}")
    })
}

fn check_file(directory: &Path, path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || is_link(&metadata) || !path.canonicalize()?.starts_with(directory) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "diagnostic log must be a regular app-data file",
        ));
    }
    Ok(())
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn open_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Allow support export reads while preventing another process from interleaving writes.
        options.share_mode(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn remove_existing(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn rename_existing(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::rename(source, destination) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
