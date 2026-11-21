//! In-memory [`Hid`] used by driver unit tests.

use std::collections::VecDeque;
use std::time::Duration;

use glint_core::{Error, Result};

use crate::{pad, Hid, HidInfo};

type Responder = Box<dyn FnMut(&[u8]) -> Vec<Vec<u8>> + Send>;

/// Records everything sent and replays scripted answers.
pub struct MockHid {
    pub info: HidInfo,
    /// Every feature report sent, already padded.
    pub features: Vec<Vec<u8>>,
    /// Every output report sent, already padded.
    pub writes: Vec<Vec<u8>>,
    /// Answers for `get_feature`, consumed in order.
    pub feature_replies: VecDeque<Vec<u8>>,
    /// Pending input reports for `read`.
    pub inbox: VecDeque<Vec<u8>>,
    /// Called on every output report; returned reports are queued in `inbox`.
    pub on_write: Option<Responder>,
    /// When set, every send fails (simulates an unplugged device).
    pub fail: bool,
    scratch: Vec<u8>,
}

impl MockHid {
    pub fn new(info: HidInfo) -> Self {
        Self {
            info,
            features: Vec::new(),
            writes: Vec::new(),
            feature_replies: VecDeque::new(),
            inbox: VecDeque::new(),
            on_write: None,
            fail: false,
            scratch: Vec::new(),
        }
    }

    /// A blank `HidInfo` with the given report lengths.
    pub fn info(input_len: usize, output_len: usize, feature_len: usize) -> HidInfo {
        HidInfo {
            path: "mock".into(),
            vid: 0,
            pid: 0,
            interface: None,
            usage_page: 0,
            usage: 0,
            input_len,
            output_len,
            feature_len,
        }
    }

    fn check(&self) -> Result<()> {
        if self.fail {
            Err(Error::Io(std::io::Error::from(std::io::ErrorKind::NotConnected)))
        } else {
            Ok(())
        }
    }
}

impl Hid for MockHid {
    fn info(&self) -> &HidInfo {
        &self.info
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<()> {
        self.check()?;
        let r = pad(&mut self.scratch, report, self.info.feature_len, "feature")?.to_vec();
        self.features.push(r);
        Ok(())
    }

    fn get_feature(&mut self, report_id: u8, buf: &mut [u8]) -> Result<usize> {
        self.check()?;
        let reply = self.feature_replies.pop_front().ok_or(Error::Timeout)?;
        if reply.first() != Some(&report_id) {
            return Err(Error::protocol("mock: unexpected report id"));
        }
        let n = reply.len().min(buf.len());
        buf[..n].copy_from_slice(&reply[..n]);
        Ok(n)
    }

    fn write(&mut self, report: &[u8]) -> Result<()> {
        self.check()?;
        let r = pad(&mut self.scratch, report, self.info.output_len, "output")?.to_vec();
        if let Some(f) = self.on_write.as_mut() {
            let replies = f(&r);
            self.inbox.extend(replies);
        }
        self.writes.push(r);
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<Option<usize>> {
        self.check()?;
        Ok(self.inbox.pop_front().map(|r| {
            let n = r.len().min(buf.len());
            buf[..n].copy_from_slice(&r[..n]);
            n
        }))
    }
}
