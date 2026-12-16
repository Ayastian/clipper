use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Packet {
    pub data: Arc<[u8]>,
    /// Tiempo de presentacion en 100 ns (reloj de util::now_hns).
    pub pts: i64,
    pub duration: i64,
    pub keyframe: bool,
}

#[derive(Default)]
pub struct Ring {
    pub video: VecDeque<Packet>,
    pub audio: VecDeque<Packet>,
    /// Tipos de medio serializados (MFGetAttributesAsBlob) para poder recrearlos al guardar.
    pub video_type: Option<Vec<u8>>,
    pub audio_type: Option<Vec<u8>>,
    pub video_bytes: usize,
    pub audio_bytes: usize,
    /// Tope de RAM del buffer (0 = sin tope). Si se supera, se descartan los GOP mas viejos.
    pub max_bytes: usize,
}

pub type SharedRing = Arc<Mutex<Ring>>;

pub struct Snapshot {
    pub video: Vec<Packet>,
    pub audio: Vec<Packet>,
    pub video_type: Vec<u8>,
    pub audio_type: Option<Vec<u8>>,
}

impl Ring {
    /// Vacia el buffer (al reiniciar el pipeline con otra config los paquetes viejos no sirven).
    pub fn reset(&mut self, max_bytes: usize) {
        *self = Ring { max_bytes, ..Ring::default() };
    }

    fn over_cap(&self) -> bool {
        self.max_bytes > 0 && self.video_bytes + self.audio_bytes > self.max_bytes
    }

    pub fn push_video(&mut self, p: Packet, keep_hns: i64) {
        self.video_bytes += p.data.len();
        let newest = p.pts;
        self.video.push_back(p);
        // Descarta lo viejo, pero siempre deja la cola empezando en un keyframe
        // anterior al inicio de la ventana.
        let limit = newest - keep_hns;
        loop {
            // Buscamos el segundo keyframe: si ya es anterior al limite, todo lo previo sobra.
            let second_key = self.video.iter().skip(1).position(|q| q.keyframe).map(|i| i + 1);
            match second_key {
                Some(idx) if self.video[idx].pts <= limit || self.over_cap() => {
                    for _ in 0..idx {
                        if let Some(old) = self.video.pop_front() {
                            self.video_bytes -= old.data.len();
                        }
                    }
                }
                _ => break,
            }
        }
        // Si nunca llegan keyframes (no deberia pasar), evita crecer sin limite.
        while let Some(front) = self.video.front() {
            if front.pts < limit - 30 * 10_000_000 {
                let old = self.video.pop_front().unwrap();
                self.video_bytes -= old.data.len();
            } else {
                break;
            }
        }
    }

    pub fn push_audio(&mut self, p: Packet, keep_hns: i64) {
        self.audio_bytes += p.data.len();
        let limit = p.pts - keep_hns - 5 * 10_000_000;
        self.audio.push_back(p);
        while let Some(front) = self.audio.front() {
            if front.pts < limit {
                let old = self.audio.pop_front().unwrap();
                self.audio_bytes -= old.data.len();
            } else {
                break;
            }
        }
    }

    /// Copia (barata: los datos son Arc) de los ultimos `window_hns` empezando en un keyframe.
    pub fn snapshot(&self, window_hns: i64) -> Option<Snapshot> {
        let video_type = self.video_type.clone()?;
        let last = self.video.back()?;
        let target = last.pts - window_hns;
        // Ultimo keyframe con pts <= target; si no hay, el primer keyframe disponible.
        let mut start = None;
        for (i, p) in self.video.iter().enumerate() {
            if p.keyframe {
                if p.pts <= target || start.is_none() {
                    start = Some(i);
                }
                if p.pts > target {
                    break;
                }
            }
        }
        let start = start?;
        let video: Vec<Packet> = self.video.iter().skip(start).cloned().collect();
        let t0 = video.first()?.pts;
        let t1 = last.pts + last.duration;
        let audio: Vec<Packet> = self
            .audio
            .iter()
            .filter(|a| a.pts >= t0 && a.pts < t1)
            .cloned()
            .collect();
        Some(Snapshot { video, audio, video_type, audio_type: self.audio_type.clone() })
    }
}
