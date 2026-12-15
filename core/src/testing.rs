//! Temporary git repositories for tests.

use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Oid, Repository, RepositoryInitOptions, ResetType, Signature};

pub struct TestRepo {
    path: PathBuf,
    _dir: Option<tempfile::TempDir>,
}

impl TestRepo {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(dir.path(), &options).unwrap();
        // The machine's git config must not change what the tests see.
        repo.config()
            .unwrap()
            .set_str("core.autocrlf", "false")
            .unwrap();
        Self {
            path: dir.path().to_path_buf(),
            _dir: Some(dir),
        }
    }

    pub fn at(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            _dir: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn open(&self) -> Repository {
        Repository::open(&self.path).unwrap()
    }

    pub fn write(&self, file: &str, content: impl AsRef<[u8]>) {
        let path = self.path.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Commits everything in the working tree.
    pub fn commit(&self) -> Oid {
        let repo = self.open();
        let mut index = repo.index().unwrap();
        index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
        index.update_all(["*"], None).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = Signature::now("Test", "test@example.com").unwrap();
        let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
        repo.commit(
            Some("HEAD"),
            &author,
            &author,
            "commit",
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
    }

    pub fn commit_file(&self, file: &str, content: impl AsRef<[u8]>) -> Oid {
        self.write(file, content);
        self.commit()
    }

    pub fn checkout_new(&self, branch: &str) {
        let repo = self.open();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch(branch, &head, false).unwrap();
        self.checkout(branch);
    }

    pub fn checkout(&self, branch: &str) {
        self.open()
            .set_head(&format!("refs/heads/{branch}"))
            .unwrap();
        self.reset_hard("HEAD");
    }

    pub fn reset_hard(&self, spec: &str) {
        let repo = self.open();
        let target = repo.revparse_single(spec).unwrap();
        repo.reset(&target, ResetType::Hard, None).unwrap();
    }
}
