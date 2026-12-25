use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const MAGIC: u64 = u64::from_le_bytes(*b"VItals01");
const CAPACITY: usize = 16384;
const TEXT: usize = 8;
const WORDS: usize = 7;
const UNKNOWN: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    /// Rendered by the game.
    Rendered,
    /// Made by frame generation.
    Generated,
}

/// One Present. Leave what the runtime can't measure as `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// [`crate::now`] just before Present.
    pub begin: u64,
    /// [`crate::now`] just after Present.
    pub end: u64,
    /// The runtime's own frame number, 0 without one.
    pub id: u64,
    pub kind: Kind,
    /// CPU time spent preparing the frame.
    pub cpu_us: Option<u32>,
    /// GPU execution time.
    pub gpu_us: Option<u32>,
    /// Time spent on memory copies between guest and host.
    pub copy_us: Option<u32>,
    pub draws: Option<u32>,
    /// Draws or dispatches dropped or delayed by a pipeline that wasn't ready.
    pub shader_misses: Option<u32>,
}

/// The runtime that writes the ring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub version: String,
}

#[repr(C, align(64))]
struct Header {
    magic: AtomicU64,
    record_size: AtomicU32,
    capacity: AtomicU32,
    written: AtomicU64,
    _reserved: [AtomicU64; 5],
    name: [AtomicU64; TEXT],
    version: [AtomicU64; TEXT],
}

/// `seq` is 0 while the record is being written, then its index plus one. A reader that sees the
/// same `seq` before and after knows the record didn't change under it.
#[repr(C, align(64))]
struct Slot {
    seq: AtomicU64,
    words: [AtomicU64; WORDS],
}

#[repr(C)]
struct Shared {
    header: Header,
    slots: [Slot; CAPACITY],
}

/// Holds the latest 16384 frames. Lock-free, so that writing one can't slow down a Present.
pub struct Ring(&'static Shared);

fn pack(low: Option<u32>, high: Option<u32>) -> u64 {
    u64::from(low.unwrap_or(UNKNOWN)) | u64::from(high.unwrap_or(UNKNOWN)) << 32
}

fn unpack(word: u64) -> (Option<u32>, Option<u32>) {
    let known = |v: u32| (v != UNKNOWN).then_some(v);
    (known(word as u32), known((word >> 32) as u32))
}

fn store_text(to: &[AtomicU64; TEXT], text: &str) {
    let mut bytes = [0u8; TEXT * 8];
    let mut len = text.len().min(bytes.len());
    // Cutting a character in half would make the text invalid.
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    bytes[..len].copy_from_slice(&text.as_bytes()[..len]);
    for (word, chunk) in to.iter().zip(bytes.chunks_exact(8)) {
        word.store(u64::from_le_bytes(chunk.try_into().unwrap()), Ordering::Relaxed);
    }
}

fn load_text(from: &[AtomicU64; TEXT]) -> String {
    let bytes: Vec<u8> = from
        .iter()
        .flat_map(|w| w.load(Ordering::Relaxed).to_le_bytes())
        .take_while(|&b| b != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Ring {
    /// Private to this process. Its memory is never freed.
    pub fn local() -> Self {
        let layout = std::alloc::Layout::new::<Shared>();
        // SAFETY: the layout isn't empty, and all zeroes is a valid `Shared`.
        let shared = unsafe {
            let memory = std::alloc::alloc_zeroed(layout);
            if memory.is_null() {
                std::alloc::handle_alloc_error(layout);
            }
            &*memory.cast::<Shared>()
        };
        Self(shared)
    }

    pub fn create_shared(pid: u32, name: &str, version: &str) -> Option<Self> {
        let ring = Self::map(pid, true)?;
        let header = &ring.0.header;
        store_text(&header.name, name);
        store_text(&header.version, version);
        header.record_size.store(size_of::<Slot>() as u32, Ordering::Relaxed);
        header.capacity.store(CAPACITY as u32, Ordering::Relaxed);
        header.magic.store(MAGIC, Ordering::Release);
        Some(ring)
    }

    /// `None` when process `pid` has no ring, or one from another version of this crate.
    pub fn open_shared(pid: u32) -> Option<Self> {
        let ring = Self::map(pid, false)?;
        let header = &ring.0.header;
        let valid = header.magic.load(Ordering::Acquire) == MAGIC
            && header.record_size.load(Ordering::Relaxed) as usize == size_of::<Slot>()
            && header.capacity.load(Ordering::Relaxed) as usize == CAPACITY;
        valid.then_some(ring)
    }

    fn map(pid: u32, create: bool) -> Option<Self> {
        let view = crate::sys::map(pid, size_of::<Shared>(), create)?;
        // SAFETY: the view is page-aligned, `Shared` bytes long, never unmapped, and holds only atomics.
        Some(Self(unsafe { &*view.cast::<Shared>() }))
    }

    pub fn info(&self) -> Info {
        Info {
            name: load_text(&self.0.header.name),
            version: load_text(&self.0.header.version),
        }
    }

    /// The number of frames written so far. A new reader starts here to see only new ones.
    pub fn written(&self) -> u64 {
        self.0.header.written.load(Ordering::Acquire)
    }

    #[inline]
    pub fn push(&self, f: &Frame) {
        let index = self.0.header.written.fetch_add(1, Ordering::AcqRel);
        let slot = &self.0.slots[index as usize % CAPACITY];
        slot.seq.swap(0, Ordering::AcqRel);
        let words = [
            f.begin,
            f.end,
            f.id,
            f.kind as u64,
            pack(f.cpu_us, f.gpu_us),
            pack(f.copy_us, f.draws),
            pack(f.shader_misses, None),
        ];
        for (to, word) in slot.words.iter().zip(words) {
            to.store(word, Ordering::Release);
        }
        slot.seq.store(index + 1, Ordering::Release);
    }

    /// Appends the frames from `cursor` on and moves it past them. Returns how
    /// many were overwritten before they could be read.
    pub fn read(&self, cursor: &mut u64, out: &mut Vec<Frame>) -> u64 {
        let end = self.written();
        let oldest = end.saturating_sub(CAPACITY as u64);
        let mut lost = oldest.saturating_sub(*cursor);
        *cursor = (*cursor).max(oldest);
        while *cursor < end {
            let slot = &self.0.slots[*cursor as usize % CAPACITY];
            let seq = slot.seq.load(Ordering::Acquire);
            if seq < *cursor + 1 {
                break;
            }
            let words: [u64; WORDS] = std::array::from_fn(|i| slot.words[i].load(Ordering::Acquire));
            if seq == *cursor + 1 && slot.seq.load(Ordering::Acquire) == seq {
                let (cpu_us, gpu_us) = unpack(words[4]);
                let (copy_us, draws) = unpack(words[5]);
                let kind = match words[3] {
                    1 => Kind::Rendered,
                    2 => Kind::Generated,
                    _ => Kind::Unknown,
                };
                let shader_misses = unpack(words[6]).0;
                out.push(Frame {
                    begin: words[0],
                    end: words[1],
                    id: words[2],
                    kind,
                    cpu_us,
                    gpu_us,
                    copy_us,
                    draws,
                    shader_misses,
                });
            } else {
                lost += 1;
            }
            *cursor += 1;
        }
        lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_overrun() {
        let ring = Ring::local();
        let sent = Frame {
            begin: 5,
            end: 9,
            id: 3,
            kind: Kind::Generated,
            gpu_us: Some(7),
            shader_misses: Some(0),
            ..Default::default()
        };
        ring.push(&sent);
        let (mut cursor, mut got) = (0, Vec::new());
        assert_eq!(ring.read(&mut cursor, &mut got), 0);
        assert_eq!(got, [sent]);
        for id in 0..CAPACITY as u64 + 10 {
            ring.push(&Frame {
                id,
                ..Default::default()
            });
        }
        got.clear();
        assert_eq!(ring.read(&mut cursor, &mut got), 10);
        assert_eq!(got.len(), CAPACITY);
        assert_eq!(got.last().unwrap().id, CAPACITY as u64 + 9);
    }

    #[cfg(windows)]
    #[test]
    fn shared_memory() {
        assert!(Ring::open_shared(u32::MAX).is_none());
        let writer = Ring::create_shared(std::process::id(), "test", "1.2").unwrap();
        let reader = Ring::open_shared(std::process::id()).unwrap();
        assert_eq!(
            reader.info(),
            Info {
                name: "test".into(),
                version: "1.2".into()
            }
        );
        writer.push(&Frame {
            id: 42,
            ..Default::default()
        });
        let mut got = Vec::new();
        reader.read(&mut 0, &mut got);
        assert_eq!(got[0].id, 42);
    }

    #[test]
    fn concurrent_writers() {
        let ring = Ring::local();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    (1..=2000).for_each(|n| {
                        ring.push(&Frame {
                            begin: n,
                            end: n * 2,
                            id: n * 3,
                            ..Default::default()
                        })
                    })
                });
            }
        });
        let mut got = Vec::new();
        assert_eq!(ring.read(&mut 0, &mut got), 0);
        assert_eq!(got.len(), 8000);
        assert!(got.iter().all(|f| f.end == f.begin * 2 && f.id == f.begin * 3));
    }
}
