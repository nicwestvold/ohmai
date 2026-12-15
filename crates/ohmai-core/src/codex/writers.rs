//! Match writable descriptors by device and inode without asking the kernel for file
//! paths, process arguments or environment variables. Only a complete sample, one that
//! inspected every `codex` process, can say that no process holds a file.
use std::{collections::HashMap, fs::Metadata, mem::MaybeUninit, os::unix::fs::MetadataExt};

type FileId = (u64, u64);

fn identity(file: &Metadata) -> FileId {
    (file.dev(), file.ino())
}

// Darwin sys/proc_info.h definitions missing from libc.
const PROC_UID_ONLY: u32 = 4;
const PROC_PIDFDVNODEINFO: i32 = 1;
const FWRITE: u32 = 2;

#[repr(C)]
struct VnodeFdInfo {
    // struct proc_fileinfo
    open_flags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guard_flags: u32,
    vnode: libc::vnode_info,
}

fn writable_file(pid: i32, fd: i32) -> Option<FileId> {
    let mut info = MaybeUninit::<VnodeFdInfo>::zeroed();
    let size = size_of::<VnodeFdInfo>() as i32;
    // SAFETY: the buffer has the layout and size of Darwin's vnode_fdinfo.
    let bytes = unsafe {
        libc::proc_pidfdinfo(pid, fd, PROC_PIDFDVNODEINFO, info.as_mut_ptr().cast(), size)
    };
    if bytes != size {
        return None;
    }
    // SAFETY: the kernel filled the whole structure, consisting only of integer fields.
    let info = unsafe { info.assume_init() };
    let stat = info.vnode.vi_stat;
    (info.open_flags & FWRITE != 0).then_some((stat.vst_dev.into(), stat.vst_ino))
}

fn is_codex(pid: i32) -> bool {
    let mut name = [0u8; 64];
    // SAFETY: name is a writable buffer of the given length.
    let len = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    len == 5 && &name[..5] == b"codex"
}

/// Writable holders by file identity: `None` marks a file held by more than one process.
#[derive(Default)]
pub(super) struct Writers {
    held: HashMap<FileId, Option<u32>>,
    complete: bool,
}

impl Writers {
    /// The single process holding the file for writing.
    pub(super) fn get(&self, file: &Metadata) -> Option<u32> {
        self.held.get(&identity(file)).copied().flatten()
    }

    /// Whether any `codex` process holds the file for writing. `None` when the sample
    /// was cut short, so a missing writer proves nothing.
    pub(super) fn holds(&self, file: &Metadata) -> Option<bool> {
        let held = self.held.contains_key(&identity(file));
        (held || self.complete).then_some(held)
    }

    // Discard unrelated file identities before retaining a sample across ticks.
    pub(super) fn restrict<'a>(&mut self, files: impl Iterator<Item = &'a Metadata>) {
        self.held = files
            .filter_map(|file| {
                let id = identity(file);
                Some((id, *self.held.get(&id)?))
            })
            .collect();
    }

    pub(super) fn scan() -> Self {
        let mut writers = Self::default();
        let mut pids = vec![0i32; 8192];
        let capacity = size_of_val(pids.as_slice()) as i32;
        // SAFETY: proc_listpids takes and returns byte counts. Limit it to this user.
        let bytes = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                libc::geteuid(),
                pids.as_mut_ptr().cast(),
                capacity,
            )
        };
        if bytes <= 0 || bytes >= capacity {
            return Self::default();
        }
        let mut budget = 8192;
        for &pid in &pids[..bytes as usize / size_of::<i32>()] {
            if pid > 0 && is_codex(pid) && !writers.inspect(pid, &mut budget) {
                // A capped search could miss a second writer.
                return Self::default();
            }
        }
        writers.complete = true;
        writers
    }

    fn inspect(&mut self, pid: i32, budget: &mut usize) -> bool {
        let mut fds = [libc::proc_fdinfo {
            proc_fd: -1,
            proc_fdtype: 0,
        }; 2048];
        let capacity = size_of_val(&fds) as i32;
        // SAFETY: PROC_PIDLISTFDS writes an array of proc_fdinfo up to capacity bytes.
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                capacity,
            )
        };
        let count = bytes.max(0) as usize / size_of::<libc::proc_fdinfo>();
        // SAFETY: signal 0 only checks that the process exists.
        let failed = bytes <= 0 && unsafe { libc::kill(pid, 0) } == 0;
        if failed || bytes >= capacity || count > *budget {
            return false;
        }
        *budget -= count;
        for fd in &fds[..count] {
            if fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32
                && let Some(id) = writable_file(pid, fd.proc_fd)
            {
                let pid = pid as u32;
                let writer = self.held.entry(id).or_insert(Some(pid));
                if *writer != Some(pid) {
                    *writer = None;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_only_while_a_writable_descriptor_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout-test.jsonl");
        let output = std::fs::File::create(&path).unwrap();
        let info = output.metadata().unwrap();
        let _reader = std::fs::File::open(&path).unwrap();
        let probe = || {
            let mut writers = Writers::default();
            assert!(writers.inspect(std::process::id() as i32, &mut 8192));
            writers.complete = true;
            (writers.get(&info), writers.holds(&info))
        };
        assert_eq!(probe(), (Some(std::process::id()), Some(true)));
        drop(output);
        assert_eq!(probe(), (None, Some(false)));
        // A sample cut short can confirm a writer but never rule one out.
        assert_eq!(Writers::default().holds(&info), None);
    }
}
