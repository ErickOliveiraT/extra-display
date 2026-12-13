//! Protocolo de fio: [len u32 LE][tipo u8][corpo]; len cobre tipo + corpo. Inteiros em little-endian.

pub const PORT: u16 = 38500;
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

pub const TOUCH_DOWN: u8 = 0;
pub const TOUCH_MOVE: u8 = 1;
pub const TOUCH_UP: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// cliente -> servidor
    Hello { width: u32, height: u32, refresh: u32 },
    /// servidor -> cliente
    Config { width: u32, height: u32 },
    /// servidor -> cliente: uma access unit H.264 (Annex-B)
    Video { pts_us: u64, key: bool, data: Vec<u8> },
    /// cliente -> servidor; x,y normalizados em 0..1
    Touch { id: u32, action: u8, x: f32, y: f32, pressure: f32 },
    Ping(u64),
    Pong(u64),
}

#[derive(Debug, PartialEq)]
pub enum DecodeError {
    Short,
    UnknownType(u8),
}

struct Rd<'a>(&'a [u8]);
impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.0.len() < n {
            return Err(DecodeError::Short);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> Result<u32, DecodeError> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Result<u64, DecodeError> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn f32(&mut self) -> Result<f32, DecodeError> { Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
}

impl Msg {
    /// Serializa com o prefixo de tamanho.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![0u8; 4];
        match self {
            Msg::Hello { width, height, refresh } => {
                b.push(1);
                for v in [width, height, refresh] { b.extend(v.to_le_bytes()); }
            }
            Msg::Config { width, height } => {
                b.push(2);
                for v in [width, height] { b.extend(v.to_le_bytes()); }
            }
            Msg::Video { pts_us, key, data } => {
                b.push(3);
                b.extend(pts_us.to_le_bytes());
                b.push(*key as u8);
                b.extend(data);
            }
            Msg::Touch { id, action, x, y, pressure } => {
                b.push(4);
                b.extend(id.to_le_bytes());
                b.push(*action);
                for v in [x, y, pressure] { b.extend(v.to_le_bytes()); }
            }
            Msg::Ping(v) => { b.push(5); b.extend(v.to_le_bytes()); }
            Msg::Pong(v) => { b.push(6); b.extend(v.to_le_bytes()); }
        }
        let len = (b.len() - 4) as u32;
        b[..4].copy_from_slice(&len.to_le_bytes());
        b
    }

    /// Decodifica um frame sem o prefixo de tamanho (tipo + corpo).
    pub fn decode(frame: &[u8]) -> Result<Msg, DecodeError> {
        let mut r = Rd(frame);
        Ok(match r.u8()? {
            1 => Msg::Hello { width: r.u32()?, height: r.u32()?, refresh: r.u32()? },
            2 => Msg::Config { width: r.u32()?, height: r.u32()? },
            3 => {
                let pts_us = r.u64()?;
                let key = r.u8()? != 0;
                Msg::Video { pts_us, key, data: r.0.to_vec() }
            }
            4 => Msg::Touch { id: r.u32()?, action: r.u8()?, x: r.f32()?, y: r.f32()?, pressure: r.f32()? },
            5 => Msg::Ping(r.u64()?),
            6 => Msg::Pong(r.u64()?),
            t => return Err(DecodeError::UnknownType(t)),
        })
    }
}

/// Divide um fluxo Annex-B H.264 em access units, usando NAL AUD (tipo 9) como delimitador.
#[derive(Default)]
pub struct AuSplitter {
    buf: Vec<u8>,
}

impl AuSplitter {
    pub fn new() -> Self { Self::default() }

    /// Alimenta bytes; devolve as AUs completas (cada uma começa em um AUD).
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut starts = Vec::new();
        let b = &self.buf;
        let mut i = 0;
        while i + 4 < b.len() {
            if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 && b[i + 3] & 0x1f == 9 {
                // início com 3 bytes; inclui o zero anterior se houver
                starts.push(if i > 0 && b[i - 1] == 0 { i - 1 } else { i });
                i += 4;
            } else {
                i += 1;
            }
        }
        let mut out = Vec::new();
        if starts.len() >= 2 {
            for w in starts.windows(2) {
                out.push(self.buf[w[0]..w[1]].to_vec());
            }
            let last = *starts.last().unwrap();
            self.buf.drain(..last);
        } else if starts.len() == 1 && starts[0] > 0 {
            self.buf.drain(..starts[0]);
        }
        out
    }
}

/// True se a AU contém um NAL IDR (tipo 5).
pub fn is_keyframe(au: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            if au[i + 3] & 0x1f == 5 { return true; }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(m: Msg) {
        let e = m.encode();
        assert_eq!(u32::from_le_bytes(e[..4].try_into().unwrap()) as usize, e.len() - 4);
        assert_eq!(Msg::decode(&e[4..]).unwrap(), m);
    }

    #[test]
    fn roundtrips() {
        roundtrip(Msg::Hello { width: 2560, height: 1600, refresh: 60 });
        roundtrip(Msg::Config { width: 1280, height: 800 });
        roundtrip(Msg::Video { pts_us: 123456789, key: true, data: vec![0, 0, 0, 1, 9, 0xf0] });
        roundtrip(Msg::Touch { id: 3, action: TOUCH_MOVE, x: 0.25, y: 0.75, pressure: 0.5 });
        roundtrip(Msg::Ping(7));
        roundtrip(Msg::Pong(8));
    }

    #[test]
    fn decode_errors() {
        assert_eq!(Msg::decode(&[]), Err(DecodeError::Short));
        assert_eq!(Msg::decode(&[99]), Err(DecodeError::UnknownType(99)));
        assert_eq!(Msg::decode(&[1, 0, 0]), Err(DecodeError::Short));
    }

    #[test]
    fn splits_access_units() {
        let au1 = [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x65, 1, 2, 3];
        let au2 = [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x41, 4, 5];
        let au3 = [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x41, 6];
        let mut s = AuSplitter::new();
        let mut all = vec![];
        all.extend(au1); all.extend(au2); all.extend(au3);
        let mut out = vec![];
        // alimenta em pedaços de 5 bytes para exercitar fronteiras
        for c in all.chunks(5) { out.extend(s.push(c)); }
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], au1);
        assert_eq!(out[1], au2);
        assert!(is_keyframe(&out[0]));
        assert!(!is_keyframe(&out[1]));
    }
}
