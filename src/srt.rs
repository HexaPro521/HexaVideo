//! SubRip subtitles.

use crate::model::*;

pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn time(s: &str) -> Option<f64> {
    let s = s.trim().split_whitespace().next()?.replace(',', ".");
    s.split(':').try_fold(0.0, |a, p| Some(a * 60.0 + p.parse::<f64>().ok()?))
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out += &rest[..i];
        match rest[i..].find('>') {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                rest = &rest[i..];
                break;
            }
        }
    }
    out + rest
}

pub fn parse(text: &str) -> Vec<Cue> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut cues: Vec<Cue> = vec![];
    for block in text.split("\n\n") {
        let mut lines = block.lines();
        let Some((a, b)) = lines.by_ref().find_map(|l| l.split_once("-->")) else { continue };
        let (Some(start), Some(end)) = (time(a), time(b)) else { continue };
        let body = strip_tags(&lines.collect::<Vec<_>>().join("\n")).trim().to_string();
        if !body.is_empty() && end > start {
            cues.push(Cue { start, end, text: body });
        }
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// Add the cues as titles on a new track at the top.
pub fn import(p: &mut Project, cues: &[Cue]) {
    let t = p.add_track(TrackKind::Video);
    p.tracks[t].name = "Subtitles".into();
    let fps = p.fps.get();
    let k = p.height as f32 / 1080.0;
    for c in cues {
        let (a, b) = ((c.start * fps).round() as i64, (c.end * fps).round() as i64);
        let props = TextProps {
            text: c.text.clone(),
            size: 52.0 * k,
            outline: 3.0 * k,
            shadow: false,
            wrap: 80.0,
            ..Default::default()
        };
        let name = c.text.lines().next().unwrap_or("").to_string();
        let mut clip = Clip::new(p.new_id(), name, ClipKind::Text(Box::new(props)), a, b - a);
        clip.y = (p.height as f32 * 0.39).into();
        p.overwrite(t, clip);
    }
}

fn stamp(s: f64) -> String {
    let ms = (s * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// The markers as a list of chapters, as video sites read it from a description. It must begin at 0:00.
pub fn chapters(p: &Project) -> String {
    let fps = p.fps.get();
    let time = |f: i64| {
        let s = (f as f64 / fps + 1e-6) as i64;
        if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
    };
    let mut out = String::new();
    if p.markers.first().is_some_and(|m| m.frame as f64 >= fps) {
        out += "0:00 Start\n";
    }
    for m in &p.markers {
        out += &format!("{} {}\n", time(m.frame), m.name.trim());
    }
    out
}

/// All titles on one track as SRT.
pub fn export(p: &Project, track: &Track) -> String {
    let fps = p.fps.get();
    let texts = track.clips.iter().filter_map(|c| match &c.kind {
        ClipKind::Text(t) => Some((c, &t.text)),
        _ => None,
    });
    texts
        .enumerate()
        .map(|(i, (c, t))| {
            format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(c.start as f64 / fps), stamp(c.end() as f64 / fps), t.trim())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markers_become_chapters() {
        let mut p = Project::default();
        assert_eq!(chapters(&p), "");
        let fps = p.fps.get();
        for (s, n) in [(65.0, "Trip"), (3725.0, " Home ")] {
            p.markers.push(Marker { frame: (s * fps).round() as i64, name: n.into(), color: [0; 3] });
        }
        assert_eq!(chapters(&p), "0:00 Start\n1:05 Trip\n1:02:05 Home\n");
        p.markers[0].frame = 0;
        assert_eq!(chapters(&p), "0:00 Trip\n1:02:05 Home\n");
    }
    #[test]
    fn round_trip() {
        let c = parse("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello</i>\r\nworld\r\n\r\n2\n00:01:00,000 --> 00:01:02,000 X1:1\nTwo\n");
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].start, c[0].end, c[0].text.as_str()), (1.5, 3.0, "Hello\nworld"));
        let mut p = Project::default();
        import(&mut p, &c);
        let t = p.tracks.iter().find(|t| t.name == "Subtitles").unwrap();
        let out = export(&p, t);
        assert!(out.starts_with("1\n00:00:01,500 --> 00:00:03,000\nHello\nworld\n\n2\n00:01:00,000"), "{out}");
    }
}
