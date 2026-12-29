use super::*;

/// Pass-through `Vfs` methods for the fixtures below: each impl writes out the methods whose
/// behavior it bends and names the rest here, so the injected fault is the only thing its impl
/// shows. The first argument is the field holding the wrapped backend.
macro_rules! forward_vfs {
    ($inner:tt; $($method:ident),+ $(,)?) => {
        $(forward_vfs!(@method $inner, $method);)+
    };
    (@method $inner:tt, caps) => {
        fn caps(&self) -> VfsCaps { self.$inner.caps() }
    };
    (@method $inner:tt, display) => {
        fn display(&self) -> String { self.$inner.display() }
    };
    (@method $inner:tt, identity) => {
        fn identity(&self) -> String { self.$inner.identity() }
    };
    (@method $inner:tt, local_root) => {
        fn local_root(&self) -> Option<&syncdash::fs::local_root::LocalRoot> {
            self.$inner.local_root()
        }
    };
    (@method $inner:tt, connect) => {
        fn connect(&self) -> VfsResult<()> { self.$inner.connect() }
    };
    (@method $inner:tt, stat) => {
        fn stat(&self, rel: &str) -> VfsResult<Option<VMeta>> { self.$inner.stat(rel) }
    };
    (@method $inner:tt, read_dir) => {
        fn read_dir(&self, rel: &str) -> VfsResult<Vec<VDirEntry>> { self.$inner.read_dir(rel) }
    };
    (@method $inner:tt, open_read) => {
        fn open_read(&self, rel: &str) -> VfsResult<Box<dyn ReadStream>> {
            self.$inner.open_read(rel)
        }
    };
    (@method $inner:tt, read_range) => {
        fn read_range(&self, rel: &str, off: u64, len: u32) -> VfsResult<Vec<u8>> {
            self.$inner.read_range(rel, off, len)
        }
    };
    (@method $inner:tt, read_link) => {
        fn read_link(&self, rel: &str) -> VfsResult<String> { self.$inner.read_link(rel) }
    };
    (@method $inner:tt, mkdir_all) => {
        fn mkdir_all(&self, rel: &str) -> VfsResult<()> { self.$inner.mkdir_all(rel) }
    };
    (@method $inner:tt, open_write) => {
        fn open_write(&self, rel: &str, hint: &WriteHint) -> VfsResult<Box<dyn WriteStaged>> {
            self.$inner.open_write(rel, hint)
        }
    };
    (@method $inner:tt, rename) => {
        fn rename(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
            self.$inner.rename(from_rel, to_rel)
        }
    };
    (@method $inner:tt, rename_noreplace) => {
        fn rename_noreplace(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
            self.$inner.rename_noreplace(from_rel, to_rel)
        }
    };
    (@method $inner:tt, remove_file) => {
        fn remove_file(&self, rel: &str) -> VfsResult<()> { self.$inner.remove_file(rel) }
    };
    (@method $inner:tt, remove_dir) => {
        fn remove_dir(&self, rel: &str) -> VfsResult<()> { self.$inner.remove_dir(rel) }
    };
    (@method $inner:tt, set_mtime) => {
        fn set_mtime(&self, rel: &str, mtime_ms: i64) -> VfsResult<()> {
            self.$inner.set_mtime(rel, mtime_ms)
        }
    };
    (@method $inner:tt, set_mode) => {
        fn set_mode(&self, rel: &str, mode: u32) -> VfsResult<()> {
            self.$inner.set_mode(rel, mode)
        }
    };
    (@method $inner:tt, make_symlink) => {
        fn make_symlink(&self, rel: &str, target: &str) -> VfsResult<()> {
            self.$inner.make_symlink(rel, target)
        }
    };
    (@method $inner:tt, free_space) => {
        fn free_space(&self) -> VfsResult<Option<(u64, u64)>> { self.$inner.free_space() }
    };
}

/// A route fixture backed by real files. It can hide its local capability to model a protocol
/// root, or expose it while denying `local_trash` to model a local root that cannot reach the
/// default store. That distinction pins routing without depending on mounted media.
pub(super) struct RouteFixture(
    pub(super) syncdash::fs::vfs::local::LocalVfs,
    pub(super) Medium,
    pub(super) bool,
);

impl syncdash::fs::vfs::Vfs for RouteFixture {
    fn caps(&self) -> VfsCaps {
        VfsCaps {
            medium: self.1,
            local_trash: false,
            ..self.0.caps()
        }
    }
    fn local_root(&self) -> Option<&syncdash::fs::local_root::LocalRoot> {
        if self.2 {
            Some(self.0.local_root())
        } else {
            None
        }
    }
    forward_vfs!(0;
        display, identity, connect, stat, read_dir, open_read, read_range, read_link, mkdir_all,
        open_write, rename, rename_noreplace, remove_file, remove_dir, set_mtime, set_mode,
        make_symlink, free_space,
    );
}
