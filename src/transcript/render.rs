use crate::transcript::model::{Cue, Format};

pub fn render(format: Format, cues: &[Cue]) -> String {
    match format {
        Format::Text => render_text(cues),
        Format::Srt => render_timed(cues, true, true, 0),
        Format::Vtt => format!("WEBVTT\n\n{}", render_timed(cues, false, false, 0)),
    }
}

/// Render cues starting at `start_cue_idx` up to an optional `max_chars` character cap.
/// Returns `(rendered, emitted_cues, next_cue_idx)`. Always emits at least 1 cue when
/// `start_cue_idx < cues.len()` so cursor pagination always makes forward progress.
pub fn render_chunk(
    format: Format,
    cues: &[Cue],
    start_cue_idx: usize,
    max_chars: Option<usize>,
) -> (String, usize, usize) {
    if start_cue_idx >= cues.len() {
        let empty = match format {
            Format::Vtt => "WEBVTT\n\n".to_string(),
            Format::Text | Format::Srt => String::new(),
        };
        return (empty, 0, cues.len());
    }
    let slice = &cues[start_cue_idx..];
    let Some(limit) = max_chars else {
        let rendered = match format {
            Format::Text => render_text(slice),
            Format::Srt => render_timed(slice, true, true, start_cue_idx),
            Format::Vtt => format!(
                "WEBVTT\n\n{}",
                render_timed(slice, false, false, start_cue_idx)
            ),
        };
        return (rendered, slice.len(), cues.len());
    };

    let mut out = match format {
        Format::Vtt => String::from("WEBVTT\n\n"),
        Format::Text | Format::Srt => String::new(),
    };
    let mut char_len = out.chars().count();
    let mut emitted = 0;
    for (offset, cue) in slice.iter().enumerate() {
        let piece = render_single_cue(format, cue, start_cue_idx + offset);
        let piece_chars = piece.chars().count();
        if emitted > 0 && char_len + piece_chars > limit {
            break;
        }
        out.push_str(&piece);
        char_len += piece_chars;
        emitted += 1;
    }
    (out, emitted, start_cue_idx + emitted)
}

fn render_single_cue(format: Format, cue: &Cue, index: usize) -> String {
    match format {
        Format::Text => format!("{}\n", cue.text),
        Format::Srt => format_timed_cue(cue, index, true, true),
        Format::Vtt => format_timed_cue(cue, index, false, false),
    }
}

fn format_timed_cue(cue: &Cue, index: usize, comma: bool, numbered: bool) -> String {
    let mut out = String::new();
    if numbered {
        out.push_str(&format!("{}\n", index + 1));
    }
    let end = cue.start_ms.saturating_add(cue.duration_ms);
    out.push_str(&timestamp(cue.start_ms, comma));
    out.push_str(" --> ");
    out.push_str(&timestamp(end, comma));
    out.push('\n');
    out.push_str(&cue.text);
    out.push_str("\n\n");
    out
}

fn render_text(cues: &[Cue]) -> String {
    let mut out = cues
        .iter()
        .map(|cue| cue.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn render_timed(cues: &[Cue], comma: bool, numbered: bool, index_offset: usize) -> String {
    let mut out = String::new();
    for (offset, cue) in cues.iter().enumerate() {
        out.push_str(&format_timed_cue(
            cue,
            index_offset + offset,
            comma,
            numbered,
        ));
    }
    out
}

fn timestamp(ms: u64, comma: bool) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    let sep = if comma { ',' } else { '.' };
    format!("{hours:02}:{minutes:02}:{seconds:02}{sep}{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::model::{Cue, Format};

    fn cues_from_saved_fixture() -> Vec<Cue> {
        let body: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/youtube/transcript.timed.json"))
                .unwrap();
        body["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|event| {
                let text: String = event["segs"]
                    .as_array()?
                    .iter()
                    .filter_map(|seg| seg["utf8"].as_str())
                    .collect();
                let text = text.trim().to_string();
                if text.is_empty() {
                    return None;
                }
                Some(Cue {
                    start_ms: event["tStartMs"].as_u64().unwrap(),
                    duration_ms: event["dDurationMs"].as_u64().unwrap_or(0),
                    text,
                })
            })
            .collect()
    }

    #[test]
    fn renders_the_saved_timed_list_into_each_format() {
        let cues = cues_from_saved_fixture();
        assert_eq!(
            render(Format::Text, &cues),
            include_str!("../../fixtures/youtube/transcript.timed.text")
        );
        assert_eq!(
            render(Format::Srt, &cues),
            include_str!("../../fixtures/youtube/transcript.timed.srt")
        );
        assert_eq!(
            render(Format::Vtt, &cues),
            include_str!("../../fixtures/youtube/transcript.timed.vtt")
        );
    }

    #[test]
    fn srt_keeps_a_newline_inside_one_cue() {
        let cues = vec![Cue {
            start_ms: 0,
            duration_ms: 1000,
            text: "line a\nline b".to_string(),
        }];
        let srt = render(Format::Srt, &cues);
        assert!(srt.contains("00:00:00,000 --> 00:00:01,000\nline a\nline b\n"));
    }
}
