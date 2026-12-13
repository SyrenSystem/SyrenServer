// Each record fits in one atomic pipe write at 44100 Hz stereo S16.
use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

const BLOCK: Duration = Duration::from_millis(20);
const BYTES: usize = 882 * 4;
const START: Duration = Duration::from_millis(160);

pub struct Window {
    target: Duration,
    audio: VecDeque<u8>,
    sent: usize,
    first: Option<Instant>,
    next_write: Instant,
}

impl Window {
    pub fn new(target_ms: u32) -> Self {
        Self {
            target: Duration::from_millis(target_ms.into()),
            audio: VecDeque::new(),
            sent: 0,
            first: None,
            next_write: Instant::now(),
        }
    }

    pub fn append(&mut self, data: &[u8]) {
        self.audio.extend(data);
    }

    pub fn buffered_ms(&self) -> u32 {
        (self.audio.len() * 1000 / (44100 * 4)) as u32
    }

    fn expire(&mut self, now: Instant) {
        if let Some(first) = &mut self.first {
            while self.sent > 0 && *first + BLOCK <= now {
                self.audio.drain(..BYTES);
                self.sent -= 1;
                *first += BLOCK;
            }
        }
    }

    pub fn pause(&mut self, now: Instant) {
        self.expire(now);
        self.sent = 0;
        self.first = None;
        self.next_write = now;
    }

    pub fn discard(&mut self) {
        self.pause(Instant::now());
        self.audio.clear();
    }

    // Return to the player command loop after each write or short wait.
    pub fn pump(&mut self, output: &mut dyn Write, now: Instant) -> io::Result<bool> {
        self.expire(now);
        if self.audio.len() < (self.sent + 1) * BYTES {
            return Ok(false);
        }
        let first = *self.first.get_or_insert(now + START);
        let deadline = first + BLOCK * (self.sent as u32 + 1);
        let due = self.next_write.max(deadline - self.target);
        if due > now {
            std::thread::sleep((due - now).min(Duration::from_millis(10)));
            return Ok(true);
        }
        if deadline <= now + BLOCK {
            // Recover from a decoder stall with a fresh presentation clock.
            self.first = Some(now + START);
        }
        let mut record = [0; BYTES + 1];
        record[0] = b'A';
        let offset = self.sent * BYTES;
        for (byte, sample) in record[1..]
            .iter_mut()
            .zip(self.audio.range(offset..offset + BYTES))
        {
            *byte = *sample;
        }
        output.write_all(&record)?;
        self.sent += 1;
        self.next_write = now + BLOCK / 2;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_while_the_oldest_block_expires() {
        let mut window = Window::new(2000);
        window.append(&[42; BYTES]);
        window.pump(&mut Vec::new(), Instant::now()).unwrap();
        window.first = Some(Instant::now() - BLOCK);
        window.discard();
        assert_eq!(window.buffered_ms(), 0);
        assert_eq!(window.sent, 0);
    }

    #[test]
    fn replay_keeps_unsent_bytes_across_packet_boundaries() {
        let mut window = Window::new(500);
        let mut pipe = Vec::new();
        let data: Vec<u8> = (0..(BYTES * 4)).map(|index| (index % 251) as u8).collect();
        let start = Instant::now();
        window.append(&data[..BYTES - 8]);
        assert!(!window.pump(&mut pipe, start).unwrap());
        window.append(&data[BYTES - 8..]);
        for index in 0..3 {
            window.pump(&mut pipe, start + BLOCK * index).unwrap();
        }
        window.pause(start + START + BLOCK);
        pipe.clear();
        for index in 0..3 {
            window
                .pump(&mut pipe, start + Duration::from_secs(2) + BLOCK * index)
                .unwrap();
        }
        let replayed: Vec<u8> = pipe
            .chunks_exact(BYTES + 1)
            .flat_map(|record| record[1..].iter().copied())
            .collect();
        assert_eq!(replayed, data[BYTES..]);
    }

    #[test]
    fn fast_start_bounded_window_pause_resume_and_skip() {
        let start = Instant::now();
        let mut window = Window::new(2000);
        let mut pipe = Vec::new();
        for index in 0..200 {
            window.append(&[index; BYTES]);
        }
        for index in 0..180 {
            let time = start + Duration::from_millis(index * 10 + 1);
            assert!(window.pump(&mut pipe, time).unwrap());
            assert_eq!(pipe.len(), (index as usize + 1) * (BYTES + 1));
            assert_eq!(pipe[pipe.len() - 1], index as u8);
        }
        assert!(window.sent <= 100);
        assert!(window.sent >= 98);

        let pause = start + Duration::from_millis(1801);
        window.pause(pause);
        assert_eq!(window.buffered_ms(), 2360);
        let resume = pause + Duration::from_secs(60);
        window.pump(&mut pipe, resume).unwrap();
        assert_eq!(*pipe.last().unwrap(), 82);
        window.discard();
        assert!(!window.pump(&mut pipe, resume).unwrap());
        window.append(&[240; BYTES]);
        window.pump(&mut pipe, resume).unwrap();
        assert_eq!(*pipe.last().unwrap(), 240);
    }
}
