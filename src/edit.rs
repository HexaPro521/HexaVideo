//! Timeline editing operations.

use crate::model::*;
use std::collections::{BTreeSet, HashMap};

pub type Selection = BTreeSet<Id>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Start,
    End,
}

/// A copied clip and the track offset it came from.
#[derive(Clone, Debug)]
pub struct Copied {
    pub track: usize,
    pub clip: Clip,
}

impl Project {
    /// Add every clip linked to one in the selection.
    pub fn with_links(&self, sel: &Selection) -> Selection {
        let links: BTreeSet<Id> =
            sel.iter().filter_map(|id| self.clip(*id)).map(|c| c.link).filter(|l| *l != 0).collect();
        let linked = self.tracks.iter().flat_map(|t| &t.clips).filter(|c| links.contains(&c.link)).map(|c| c.id);
        sel.iter().copied().chain(linked).collect()
    }

    fn editable(&self, ids: &Selection) -> Vec<Id> {
        ids.iter().copied().filter(|id| self.locate(*id).is_some_and(|(t, _)| !self.tracks[t].locked)).collect()
    }

    /// Clear `[a, b)` on a track, trimming or splitting the clips in the way.
    pub fn carve(&mut self, track: usize, a: i64, b: i64) {
        if b <= a {
            return;
        }
        let fps = self.fps.get();
        let mut out = Vec::with_capacity(self.tracks[track].clips.len() + 1);
        for mut c in std::mem::take(&mut self.tracks[track].clips) {
            if c.end() <= a || c.start >= b {
                out.push(c);
                continue;
            }
            if c.end() > b {
                let mut right = c.clone();
                right.trim_head(b - c.start, fps);
                right.trans_in = None;
                right.fade_in = 0;
                right.anim_in = None;
                if c.start < a {
                    right.id = self.new_id();
                    right.link = 0;
                }
                out.push(right);
            }
            if c.start < a {
                c.trim_tail(a - c.end(), fps);
                c.trans_out = None;
                c.fade_out = 0;
                c.anim_out = None;
                out.push(c);
            }
        }
        out.sort_by_key(|c| c.start);
        self.tracks[track].clips = out;
    }

    /// Place a clip, overwriting whatever it lands on.
    pub fn overwrite(&mut self, track: usize, clip: Clip) {
        self.carve(track, clip.start, clip.end());
        let clips = &mut self.tracks[track].clips;
        let i = clips.partition_point(|c| c.start < clip.start);
        clips.insert(i, clip);
    }

    /// Open a gap of `len` frames at `at` on all unlocked tracks.
    pub fn insert_gap(&mut self, at: i64, len: i64) {
        self.split_all(at);
        for c in self.tracks.iter_mut().filter(|t| !t.locked).flat_map(|t| &mut t.clips) {
            if c.start >= at {
                c.start += len;
            }
        }
        self.markers.iter_mut().filter(|m| m.frame >= at).for_each(|m| m.frame += len);
    }

    /// Split the given clips at a frame. Returns the ids of the right halves.
    pub fn split(&mut self, ids: &Selection, at: i64) -> Selection {
        let fps = self.fps.get();
        let mut links: HashMap<Id, Id> = HashMap::new();
        let mut made = Selection::new();
        for id in self.editable(ids) {
            let (t, i) = self.locate(id).unwrap();
            let c = &self.tracks[t].clips[i];
            if at <= c.start || at >= c.end() {
                continue;
            }
            let mut right = c.clone();
            right.id = self.new_id();
            if right.link != 0 {
                right.link = match links.get(&right.link) {
                    Some(l) => *l,
                    None => {
                        let l = self.new_id();
                        links.insert(right.link, l);
                        l
                    }
                };
            }
            let left = &mut self.tracks[t].clips[i];
            right.cut_at_start();
            right.trim_head(at - left.start, fps);
            left.cut_at_end();
            left.trim_tail(at - left.end(), fps);
            made.insert(right.id);
            self.tracks[t].clips.insert(i + 1, right);
        }
        made
    }

    pub fn split_all(&mut self, at: i64) -> Selection {
        let ids = self.tracks.iter().filter(|t| !t.locked).filter_map(|t| t.clip_at(at)).map(|c| c.id).collect();
        self.split(&ids, at)
    }

    pub fn delete(&mut self, ids: &Selection) {
        for t in self.tracks.iter_mut().filter(|t| !t.locked) {
            t.clips.retain(|c| !ids.contains(&c.id));
        }
    }

    /// Delete clips and close the holes on all unlocked tracks. Only time that
    /// is empty everywhere else is removed, so nothing goes out of sync.
    pub fn ripple_delete(&mut self, ids: &Selection) {
        let ids: Selection = self.editable(ids).into_iter().collect();
        let mut spans: Vec<(i64, i64)> = ids.iter().filter_map(|i| self.clip(*i)).map(|c| (c.start, c.end())).collect();
        self.delete(&ids);
        spans.sort_unstable();
        let mut merged: Vec<(i64, i64)> = vec![];
        for (a, b) in spans {
            match merged.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        for (a, b) in merged.into_iter().rev() {
            self.close_span(a, b);
        }
    }

    /// Cuts spans of time out of clips and closes the holes. Returns what is left of the clips.
    pub fn cut_out(&mut self, ids: &Selection, spans: &[(i64, i64)]) -> Selection {
        let mut all: Selection = self.editable(ids).into_iter().collect();
        for (a, b) in spans {
            for at in [*a, *b] {
                let right = self.split(&all, at);
                all.extend(right);
            }
        }
        let inside = |c: &Clip| spans.iter().any(|(a, b)| c.start >= *a && c.end() <= *b);
        let gone: Selection = all.iter().copied().filter(|i| self.clip(*i).is_some_and(inside)).collect();
        self.ripple_delete(&gone);
        all.retain(|i| !gone.contains(i));
        all
    }

    fn close_span(&mut self, a: i64, b: i64) {
        let mut free = vec![(a, b)];
        for c in self.tracks.iter().filter(|t| !t.locked).flat_map(|t| &t.clips) {
            free = free
                .into_iter()
                .flat_map(|(x, y)| [(x, y.min(c.start)), (x.max(c.end()), y)])
                .filter(|(x, y)| y > x)
                .collect();
            free.sort_unstable();
            free.dedup();
        }
        for (x, y) in free.into_iter().rev() {
            for c in self.tracks.iter_mut().filter(|t| !t.locked).flat_map(|t| &mut t.clips) {
                if c.start >= y {
                    c.start -= y - x;
                }
            }
            for m in &mut self.markers {
                if m.frame >= y {
                    m.frame -= y - x;
                }
            }
        }
    }

    /// Close the empty space around `at` on one track (and in sync on the rest).
    pub fn close_gap(&mut self, track: usize, at: i64) {
        let clips = &self.tracks[track].clips;
        let i = clips.partition_point(|c| c.start <= at);
        let a = if i > 0 { clips[i - 1].end() } else { 0 };
        if let Some(next) = clips.get(i).filter(|_| a <= at) {
            let b = next.start;
            self.close_span(a, b);
        }
    }

    /// Move clips in time and across tracks, overwriting what they land on.
    pub fn move_clips(&mut self, ids: &Selection, d: i64, dtrack: i32) {
        let ids = self.editable(ids);
        let Some(first) = ids.iter().filter_map(|i| self.clip(*i)).map(|c| c.start).min() else { return };
        let d = d.max(-first);
        let na = self.first_audio() as i32;
        let n = self.tracks.len() as i32;
        let range = |t: i32| if t < na { (0, na) } else { (na, n) };
        // Positive moves away from the centre: video up, linked audio down.
        let dest = |t: i32| t + dtrack;
        let ok = ids.iter().all(|id| {
            let t = self.locate(*id).unwrap().0 as i32;
            let (lo, hi) = range(t);
            let to = dest(t);
            to >= lo && to < hi && !self.tracks[to as usize].locked
        });
        let mut moving = vec![];
        for id in ids {
            let (t, i) = self.locate(id).unwrap();
            let mut c = self.tracks[t].clips.remove(i);
            c.start += d;
            moving.push((if ok { dest(t as i32) as usize } else { t }, c));
        }
        for (t, c) in moving {
            self.overwrite(t, c);
        }
    }

    /// Frames the clip could still extend past an edge within its footage.
    fn footage_left(&self, c: &Clip, edge: Edge) -> i64 {
        if !c.kind.timed() || c.speed <= 0.0 {
            return i64::MAX / 4;
        }
        let Some(m) = c.kind.media().and_then(|m| self.media(m)) else { return i64::MAX / 4 };
        let per = c.speed / self.fps.get();
        let before = c.src_in / per;
        let after = (m.duration - c.src_in) / per - c.dur as f64;
        let v = if (edge == Edge::Start) != c.reverse { before } else { after };
        (v + 0.01).floor().max(0.0) as i64
    }

    /// Trim one edge of clips by `d` frames. A ripple trim shifts later clips;
    /// a normal trim stops at the neighbouring clip.
    pub fn trim(&mut self, ids: &Selection, edge: Edge, d: i64, ripple: bool) {
        let ids = self.editable(ids);
        let fps = self.fps.get();
        let mut d = d;
        for id in &ids {
            let (t, i) = self.locate(*id).unwrap();
            let tr = &self.tracks[t];
            let c = &tr.clips[i];
            let foot = self.footage_left(c, edge);
            match edge {
                Edge::Start => {
                    let room = if ripple {
                        foot
                    } else {
                        foot.min(c.start - if i > 0 { tr.clips[i - 1].end() } else { 0 })
                    };
                    d = d.clamp(-room, c.dur - 1);
                }
                Edge::End => {
                    let room = match tr.clips.get(i + 1) {
                        Some(n) if !ripple => foot.min(n.start - c.end()),
                        _ => foot,
                    };
                    d = d.clamp(1 - c.dur, room);
                }
            }
        }
        if d == 0 || ids.is_empty() {
            return;
        }
        let pivot = ids
            .iter()
            .filter_map(|i| self.clip(*i))
            .map(Clip::end)
            .min()
            .unwrap();
        for id in &ids {
            let c = self.clip_mut(*id).unwrap();
            // A slow zoom that lasts as long as the clip keeps doing so.
            let whole = |c: &Clip| c.anim_loop.is_some_and(|a| a.kind.once() && a.phase + c.dur == a.dur);
            let follow = whole(c);
            match edge {
                Edge::Start => {
                    c.trim_head(d, fps);
                    if ripple {
                        c.start -= d;
                    }
                }
                Edge::End => c.trim_tail(d, fps),
            }
            if let Some(a) = c.anim_loop.as_mut().filter(|_| follow) {
                a.dur = a.phase + c.dur;
            }
        }
        if ripple {
            let shift = if edge == Edge::Start { -d } else { d };
            for tr in self.tracks.iter_mut().filter(|t| !t.locked) {
                for c in tr.clips.iter_mut().filter(|c| !ids.contains(&c.id) && c.start >= pivot) {
                    c.start += shift;
                }
                // Clips straddling the pivot on other tracks can end up overlapped.
                tr.clips.sort_by_key(|c| c.start);
                for i in 1..tr.clips.len() {
                    let e = tr.clips[i - 1].end();
                    tr.clips[i].start = tr.clips[i].start.max(e);
                }
            }
        }
    }

    /// Change which part of the footage a clip shows without moving the clip.
    pub fn slip(&mut self, ids: &Selection, d: i64) {
        let fps = self.fps.get();
        for id in self.editable(ids) {
            let c = self.clip(id).unwrap();
            if !c.kind.timed() {
                continue;
            }
            let Some(m) = c.kind.media().and_then(|m| self.media(m)) else { continue };
            let max = (m.duration - c.dur as f64 * c.speed / fps).max(0.0);
            let v = (c.src_in + d as f64 / fps * c.speed).clamp(0.0, max);
            self.clip_mut(id).unwrap().src_in = v;
        }
    }

    /// Change speed, adjusting the clip length to show the same footage.
    pub fn set_speed(&mut self, ids: &Selection, speed: f64, ripple: bool) {
        let speed = speed.clamp(0.05, 20.0);
        for id in self.editable(ids) {
            let Some((t, i)) = self.locate(id) else { continue };
            let c = &self.tracks[t].clips[i];
            if !c.kind.timed() || c.speed <= 0.0 {
                continue;
            }
            let old_end = c.end();
            let want = ((c.dur as f64 * c.speed / speed).round() as i64).max(1);
            let c = &mut self.tracks[t].clips[i];
            let r = want as f64 / c.dur as f64;
            c.speed = speed;
            for p in c.params_mut() {
                p.keys.iter_mut().for_each(|k| k.frame = (k.frame as f64 * r).round() as i64);
                p.keys.dedup_by_key(|k| k.frame);
            }
            c.dur = want;
            if let Some(a) = c.anim_loop.as_mut().filter(|a| a.kind.once()) {
                let k = |f: i64| (f as f64 * r).round() as i64;
                (a.dur, a.phase) = (k(a.dur), k(a.phase));
            }
            c.clamp_edges();
            let grow = self.tracks[t].clips[i].end() - old_end;
            let next = self.tracks[t].clips.get(i + 1).map(|n| n.start);
            if ripple {
                self.tracks[t].clips[i + 1..].iter_mut().for_each(|c| c.start += grow);
            } else if let Some(n) = next {
                let c = &mut self.tracks[t].clips[i];
                c.dur = c.dur.min(n - c.start);
                c.clamp_edges();
            }
        }
    }

    pub fn link(&mut self, ids: &Selection) {
        let l = self.new_id();
        ids.iter().for_each(|i| {
            if let Some(c) = self.clip_mut(*i) {
                c.link = l
            }
        });
    }

    pub fn unlink(&mut self, ids: &Selection) {
        for i in self.with_links(ids) {
            if let Some(c) = self.clip_mut(i) {
                c.link = 0;
            }
        }
    }

    /// Insert `secs` of the frame under the playhead as a still.
    pub fn freeze(&mut self, id: Id, at: i64, secs: f64) -> Option<Id> {
        let fps = self.fps.get();
        let (t, _) = self.locate(id)?;
        let c = self.clip(id)?.clone();
        if self.tracks[t].locked || !matches!(c.kind, ClipKind::Video { .. }) || at < c.start || at >= c.end() {
            return None;
        }
        let len = (secs * fps).round().max(1.0) as i64;
        let mut f = c.clone();
        f.src_in = c.src_time((at - c.start) as f64, fps);
        f.id = self.new_id();
        f.link = 0;
        f.name = format!("{} (freeze)", c.name);
        f.reverse = false;
        f.speed = 0.0;
        for p in f.params_mut() {
            *p = p.at((at - c.start) as f64).into();
        }
        f.start = at;
        f.dur = len;
        (f.fade_in, f.fade_out, f.trans_in, f.trans_out) = (0, 0, None, None);
        (f.anim_in, f.anim_out) = (None, None);
        if let Some(a) = &mut f.anim_loop {
            a.phase += at - c.start;
        }
        self.insert_gap(at, len);
        let nid = f.id;
        self.overwrite(t, f);
        Some(nid)
    }

    pub fn copy(&self, ids: &Selection) -> Vec<Copied> {
        ids.iter()
            .filter_map(|i| self.locate(*i))
            .map(|(track, c)| Copied { track, clip: self.tracks[track].clips[c].clone() })
            .collect()
    }

    /// Paste so the earliest clip starts at `at`. Returns the new ids.
    pub fn paste(&mut self, items: &[Copied], at: i64) -> Selection {
        let Some(first) = items.iter().map(|c| c.clip.start).min() else { return Selection::new() };
        let mut links: HashMap<Id, Id> = HashMap::new();
        let mut names: HashMap<Id, Id> = HashMap::new();
        let mut out = Selection::new();
        for it in items {
            let kind = if it.clip.kind.is_audio() { TrackKind::Audio } else { TrackKind::Video };
            let fits = |t: &Track| t.kind == kind && !t.locked;
            let track = match self.tracks.get(it.track) {
                Some(t) if fits(t) => it.track,
                _ => self.tracks.iter().position(fits).unwrap_or_else(|| self.add_track(kind)),
            };
            let mut c = it.clip.clone();
            c.id = self.new_id();
            if c.link != 0 {
                let old = c.link;
                c.link = match links.get(&old) {
                    Some(l) => *l,
                    None => self.new_id(),
                };
                links.insert(old, c.link);
            }
            c.start = at + c.start - first;
            names.insert(it.clip.id, c.id);
            out.insert(c.id);
            self.overwrite(track, c);
        }
        // A copied border belongs to the copy of its clip.
        for id in &out {
            if let Some(c) = self.clip_mut(*id) {
                crate::path::rename(c, &names);
            }
        }
        out
    }

    /// Put media on the timeline: its picture on `track` and its sound, linked,
    /// on an audio track. `insert` pushes later clips back instead of
    /// overwriting. Returns the new ids.
    pub fn place_media(&mut self, media: Id, track: Option<usize>, at: i64, insert: bool) -> Selection {
        let Some(m) = self.media(media).cloned() else { return Selection::new() };
        let at = at.max(0);
        let fps = self.fps.get();
        let dur = match m.kind {
            MediaKind::Image => (5.0 * fps).round() as i64,
            _ => (m.duration * fps + 0.01).floor().max(1.0) as i64,
        };
        if insert {
            self.insert_gap(at, dur);
        }
        let first_audio = self.first_audio();
        let usable = |t: usize, k: TrackKind| self.tracks.get(t).is_some_and(|t| t.kind == k && !t.locked);
        let vtrack = track.filter(|t| usable(*t, TrackKind::Video));
        let atrack = track
            .filter(|t| usable(*t, TrackKind::Audio))
            .or_else(|| vtrack.map(|v| first_audio + v).filter(|a| usable(*a, TrackKind::Audio)))
            .or_else(|| (0..self.tracks.len()).find(|t| usable(*t, TrackKind::Audio)));
        let mut out = Selection::new();
        let both = m.kind == MediaKind::Video && m.has_audio;
        let link = if both { self.new_id() } else { 0 };
        let mut vadded = 0;
        if m.kind != MediaKind::Audio {
            let t = vtrack.or_else(|| self.tracks.iter().position(|t| t.kind == TrackKind::Video && !t.locked));
            let t = t.unwrap_or_else(|| {
                vadded = 1;
                self.add_track(TrackKind::Video)
            });
            let kind = if m.kind == MediaKind::Image { ClipKind::Image { media } } else { ClipKind::Video { media } };
            let mut c = Clip::new(self.new_id(), &m.name, kind, at, dur);
            c.link = link;
            out.insert(c.id);
            self.overwrite(t, c);
        }
        if m.kind == MediaKind::Audio || both {
            let t = atrack.map(|t| t + vadded).unwrap_or_else(|| self.add_track(TrackKind::Audio));
            let mut c = Clip::new(self.new_id(), &m.name, ClipKind::Audio { media }, at, dur);
            c.link = link;
            out.insert(c.id);
            self.overwrite(t, c);
        }
        out
    }

    /// Add a generated clip on the topmost video track that is free there.
    pub fn place_generated(&mut self, name: &str, kind: ClipKind, at: i64, dur: i64) -> Id {
        let na = self.first_audio();
        // Only consider tracks above everything already on screen.
        let busy = |t: &Track| t.locked || t.clips.iter().any(|c| c.start < at + dur && c.end() > at);
        let lowest = (0..na).rev().find(|t| busy(&self.tracks[*t])).map_or(0, |t| t + 1);
        let t = if lowest < na { lowest } else { self.add_track(TrackKind::Video) };
        let c = Clip::new(self.new_id(), name, kind, at, dur);
        let id = c.id;
        self.overwrite(t, c);
        id
    }

    /// Clip ending exactly where the clip at `(track, index)` starts.
    pub fn neighbour_before(track: &Track, index: usize) -> Option<&Clip> {
        let prev = track.clips.get(index.checked_sub(1)?)?;
        (prev.end() == track.clips[index].start && prev.enabled).then_some(prev)
    }

    /// Frames worth snapping to, ignoring the given clips.
    pub fn snap_points(&self, except: &Selection, playhead: i64) -> Vec<i64> {
        let mut v = vec![0, playhead];
        v.extend(self.markers.iter().map(|m| m.frame));
        v.extend(self.in_point);
        v.extend(self.out_point);
        for c in self.tracks.iter().flat_map(|t| &t.clips).filter(|c| !except.contains(&c.id)) {
            v.extend([c.start, c.end()]);
        }
        v.sort_unstable();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        let mut p = Project::default();
        let id = p.new_id();
        p.media.push(Media {
            id,
            path: "x.mp4".into(),
            name: "x".into(),
            kind: MediaKind::Video,
            duration: 10.0,
            start: 0.0,
            width: 1920,
            height: 1080,
            fps: Fps::new(30, 1),
            has_audio: true,
            vstream: 0,
            vcodec: String::new(),
            acodec: String::new(),
            matrix: "bt709".into(),
            hdr: false,
            alpha: false,
            yuv420: true,
            proxy: None,
        });
        p
    }

    fn check(p: &Project) {
        let mut ids = BTreeSet::new();
        for t in &p.tracks {
            for c in &t.clips {
                assert!(c.dur >= 1 && c.start >= 0, "bad clip {}..{}", c.start, c.end());
                assert!(ids.insert(c.id), "duplicate id");
                assert_eq!(c.kind.is_audio(), t.kind == TrackKind::Audio);
            }
            for w in t.clips.windows(2) {
                assert!(w[0].end() <= w[1].start, "overlap on {}", t.name);
            }
        }
    }

    fn spans(p: &Project, t: usize) -> Vec<(i64, i64)> {
        p.tracks[t].clips.iter().map(|c| (c.start, c.end())).collect()
    }

    #[test]
    fn place_split_ripple() {
        let mut p = project();
        let m = p.media[0].id;
        let ids = p.place_media(m, None, 0, false);
        assert_eq!(ids.len(), 2);
        assert_eq!(p.duration(), 300);
        let right = p.split_all(100);
        assert_eq!(right.len(), 2);
        let c = p.clip(*right.first().unwrap()).unwrap();
        assert!((c.src_in - 100.0 / 30.0).abs() < 1e-9);
        assert_ne!(c.link, p.tracks[0].clips[0].link);
        let r2 = p.split_all(200);
        assert_eq!(r2.len(), 2);
        p.ripple_delete(&right);
        assert_eq!(spans(&p, 0), [(0, 100), (100, 200)]);
        assert_eq!(spans(&p, 2), [(0, 100), (100, 200)]);
        check(&p);
    }

    #[test]
    fn ripple_delete_keeps_other_tracks_in_sync() {
        let mut p = project();
        p.overwrite(0, Clip::new(100, "a", ClipKind::Adjustment, 0, 50));
        p.overwrite(0, Clip::new(101, "b", ClipKind::Adjustment, 50, 50));
        p.overwrite(1, Clip::new(102, "title", ClipKind::Adjustment, 20, 10));
        p.ripple_delete(&[100].into());
        // The title occupies 20..30, so only the 40 empty frames close up.
        assert_eq!(spans(&p, 1), [(0, 10)]);
        assert_eq!(spans(&p, 0), [(10, 60)]);
        check(&p);
    }

    #[test]
    fn overwrite_punches_hole() {
        let mut p = project();
        let m = p.media[0].id;
        p.place_media(m, None, 0, false);
        let title = Clip::new(p.new_id(), "t", ClipKind::Adjustment, 100, 50);
        p.overwrite(0, title);
        assert_eq!(spans(&p, 0), [(0, 100), (100, 150), (150, 300)]);
        assert!((p.tracks[0].clips[2].src_in - 5.0).abs() < 1e-9);
        check(&p);
    }

    #[test]
    fn trim_respects_footage_and_neighbours() {
        let mut p = project();
        let m = p.media[0].id;
        let ids = p.place_media(m, None, 50, false);
        p.trim(&ids, Edge::Start, -20, false);
        assert_eq!(spans(&p, 0), [(50, 350)], "no footage before the start");
        p.trim(&ids, Edge::Start, 30, false);
        p.trim(&ids, Edge::End, 999, false);
        assert_eq!(spans(&p, 0), [(80, 350)]);
        p.trim(&ids, Edge::Start, 20, true);
        assert_eq!(spans(&p, 0), [(80, 330)]);
        assert!((p.tracks[0].clips[0].src_in - 50.0 / 30.0).abs() < 1e-9);
        check(&p);
    }

    #[test]
    fn reversed_split_is_continuous() {
        let mut c = Clip::new(1, "r", ClipKind::Video { media: 1 }, 0, 100);
        c.reverse = true;
        let mut p = project();
        let want: Vec<f64> = (0..100).map(|f| c.src_time(f as f64, 30.0)).collect();
        c.id = p.new_id();
        p.overwrite(0, c);
        p.split_all(40);
        for f in 0..100 {
            let c = p.tracks[0].clip_at(f).unwrap();
            assert!((c.src_time((f - c.start) as f64, 30.0) - want[f as usize]).abs() < 1e-9);
        }
    }

    #[test]
    fn move_between_tracks_and_clamp() {
        let mut p = project();
        let m = p.media[0].id;
        let ids = p.place_media(m, None, 10, false);
        p.move_clips(&ids, -50, 1);
        assert_eq!(spans(&p, 1), [(0, 300)]);
        assert_eq!(spans(&p, 3), [(0, 300)]);
        p.move_clips(&ids, 5, 1);
        assert_eq!(spans(&p, 1), [(5, 305)], "no track above, so only time changes");
    }

    #[test]
    fn keyframes() {
        let mut a = Param::from(5.0);
        assert_eq!(a.at(10.0), 5.0);
        a.set_key(0, 0.0);
        a.set_key(10, 10.0);
        a.keys[0].ease = Ease::Linear;
        assert_eq!(a.at(5.0), 5.0);
        assert_eq!(a.at(99.0), 10.0);
        a.toggle_key(10);
        assert_eq!(a.at(5.0), 0.0);
    }

    #[test]
    fn speed_freeze_paste_fps_random() {
        // A deterministic random walk over the operations must keep every invariant.
        let mut p = project();
        let m = p.media[0].id;
        let mut s = 12345u64;
        let mut rnd = |n: i64| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 33) as i64) % n
        };
        for step in 0..3000 {
            let all: Vec<Id> = p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
            let pick = if all.is_empty() { 0 } else { all[rnd(all.len() as i64) as usize] };
            let sel = p.with_links(&[pick].into());
            let at = rnd(900);
            match rnd(12) {
                0 | 1 => drop(p.place_media(m, None, at, rnd(2) == 0)),
                2 | 3 => drop(p.split_all(at)),
                4 => p.ripple_delete(&sel),
                5 => p.move_clips(&sel, rnd(200) - 100, rnd(3) as i32 - 1),
                6 => p.trim(&sel, Edge::Start, rnd(100) - 50, rnd(2) == 0),
                7 => p.trim(&sel, Edge::End, rnd(100) - 50, rnd(2) == 0),
                8 => p.set_speed(&sel, 0.5 + rnd(4) as f64 * 0.5, rnd(2) == 0),
                9 => drop(p.freeze(pick, at, 1.0)),
                10 => {
                    let c = p.copy(&sel);
                    p.paste(&c, at);
                }
                _ => {
                    if step % 5 == 0 {
                        p.set_fps(COMMON_FPS[rnd(COMMON_FPS.len() as i64) as usize]);
                    }
                    p.delete(&sel)
                }
            }
            check(&p);
        }
    }
}
