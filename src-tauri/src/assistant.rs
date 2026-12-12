//! Notes, tasks, questions, and the follow-up the user reviews.
//!
//! The model runs locally. This module only builds prompts and parses what
//! comes back. Nothing here talks to Google or Zoom.

use serde::Deserialize;

use crate::asr::Segment;
use crate::db::{MeetingDetail, TaskRow};
use crate::summary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLine {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDraft {
    pub title: String,
    pub owner: String,
    pub due_ms: Option<i64>,
    pub start_ms: Option<i64>,
    pub quote: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Citation {
    pub start_ms: Option<i64>,
    pub meeting_id: Option<i64>,
    pub text: String,
}

/// WEBVTT, including Zoom's `<v Speaker>` voice tags.
pub fn parse_vtt(text: &str) -> Vec<CloudLine> {
    let mut lines = Vec::new();
    let mut start_ms = None;
    let mut end_ms = None;
    let mut buf = String::new();
    let flush = |start_ms: &mut Option<u64>,
                 end_ms: &mut Option<u64>,
                 buf: &mut String,
                 lines: &mut Vec<CloudLine>| {
        let raw = buf.trim();
        if raw.is_empty() {
            *start_ms = None;
            *end_ms = None;
            buf.clear();
            return;
        }
        if let (Some(start), Some(end)) = (*start_ms, *end_ms) {
            let (speaker, spoken) = split_speaker(raw);
            if !spoken.is_empty() {
                lines.push(CloudLine {
                    start_ms: start,
                    end_ms: end,
                    speaker,
                    text: spoken,
                });
            }
        }
        *start_ms = None;
        *end_ms = None;
        buf.clear();
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line == "WEBVTT" || line.starts_with("NOTE") {
            flush(&mut start_ms, &mut end_ms, &mut buf, &mut lines);
            continue;
        }
        if let Some((s, e)) = cue_times(line) {
            flush(&mut start_ms, &mut end_ms, &mut buf, &mut lines);
            start_ms = Some(s);
            end_ms = Some(e);
            continue;
        }
        if start_ms.is_some() && !line.chars().all(|c| c.is_ascii_digit()) {
            if !buf.is_empty() {
                buf.push(' ');
            }
            buf.push_str(line);
        }
    }
    flush(&mut start_ms, &mut end_ms, &mut buf, &mut lines);
    lines
}

fn split_speaker(text: &str) -> (String, String) {
    if let Some(rest) = text.strip_prefix("<v ") {
        if let Some((name, spoken)) = rest.split_once('>') {
            return (name.trim().to_string(), spoken.trim().to_string());
        }
    }
    if let Some((name, spoken)) = text.split_once(':') {
        if name.len() <= 40 && !name.contains(' ') || name.split_whitespace().count() <= 3 {
            let spoken = spoken.trim();
            if !spoken.is_empty() && name.chars().any(|c| c.is_alphabetic()) {
                return (name.trim().to_string(), spoken.to_string());
            }
        }
    }
    ("Speaker".into(), text.to_string())
}

fn cue_times(line: &str) -> Option<(u64, u64)> {
    let (a, b) = line.split_once("-->")?;
    Some((vtt_ms(a.trim())?, vtt_ms(b.split_whitespace().next()?)?))
}

fn vtt_ms(stamp: &str) -> Option<u64> {
    let stamp = stamp.trim();
    let mut parts = stamp.split(':').collect::<Vec<_>>();
    if parts.len() == 2 {
        parts.insert(0, "0");
    }
    if parts.len() != 3 {
        return None;
    }
    let hours: u64 = parts[0].parse().ok()?;
    let mins: u64 = parts[1].parse().ok()?;
    let sec_bits: Vec<&str> = parts[2].split(['.', ',']).collect();
    let secs: u64 = sec_bits.first()?.parse().ok()?;
    let frac = sec_bits.get(1).copied().unwrap_or("0");
    let millis: u64 = format!("{frac:0<3}")[..3].parse().ok()?;
    Some(((hours * 60 + mins) * 60 + secs) * 1000 + millis)
}

#[derive(Deserialize)]
struct TaskFile {
    items: Vec<TaskItem>,
}

#[derive(Deserialize)]
struct TaskItem {
    title: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    due: Option<String>,
    #[serde(default)]
    #[serde(rename = "startMs")]
    start_ms: Option<i64>,
    #[serde(default)]
    quote: Option<String>,
}

pub fn parse_tasks(raw: &str) -> Result<Vec<TaskDraft>, String> {
    let json = json_slice(raw).ok_or("the model did not return task JSON")?;
    let file: TaskFile = serde_json::from_str(json).map_err(|e| format!("task JSON: {e}"))?;
    let mut out = Vec::new();
    for item in file.items {
        let title = item.title.trim();
        if title.is_empty() {
            continue;
        }
        out.push(TaskDraft {
            title: title.to_string(),
            owner: {
                let owner = item.owner.trim();
                if owner.is_empty() {
                    "Me".into()
                } else {
                    owner.to_string()
                }
            },
            due_ms: item.due.as_deref().and_then(parse_due),
            start_ms: item.start_ms,
            quote: item.quote.filter(|q| !q.trim().is_empty()),
        });
    }
    Ok(out)
}

fn parse_due(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") || s.eq_ignore_ascii_case("none") {
        return None;
    }
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(12, 0, 0))
        .map(|dt| dt.and_utc().timestamp_millis())
}

fn json_slice(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end > start).then(|| &raw[start..=end])
}

pub fn task_prompt(transcript: &str) -> String {
    format!(
        r#"Extract action items from this meeting transcript. Reply with JSON only, no markdown:
{{"items":[{{"title":"short imperative","owner":"Me or a speaker name","due":"YYYY-MM-DD or null","startMs":0,"quote":"the words that committed them"}}]}}
Rules: one action per item. owner is "Me" only when the note-taker agreed to do it. startMs is the timestamp in milliseconds of the quote, or 0 if unknown. If there are no actions, return {{"items":[]}}.

Transcript:

{transcript}"#
    )
}

pub fn follow_up_prompt(title: &str, summary: &str, notes: &str, tasks: &str) -> String {
    format!(
        r#"Write a follow-up email the note-taker can send after "{title}".
Output exactly this shape:
SUBJECT: <one line>
BODY:
<the email, plain text, first person as the note-taker>

Use the summary, the note-taker's notes, and the accepted tasks. Do not invent decisions. Keep it under 180 words.

Summary:
{summary}

Notes:
{notes}

Tasks:
{tasks}
"#
    )
}

pub fn parse_follow_up(raw: &str) -> (String, String) {
    let mut subject = String::new();
    let mut body = String::new();
    let mut in_body = false;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("SUBJECT:") {
            subject = rest.trim().to_string();
            continue;
        }
        if line.trim() == "BODY:" {
            in_body = true;
            continue;
        }
        if in_body {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(line);
        }
    }
    if subject.is_empty() {
        subject = "Follow-up".into();
    }
    if body.trim().is_empty() {
        body = raw.trim().to_string();
    }
    (subject, body.trim().to_string())
}

pub fn ask_prompt(question: &str, context: &str) -> String {
    format!(
        r#"Answer the question using only the meeting material below. If it is not in the material, say so.
When you use a transcript moment, cite it as [mm:ss]. When you use a whole meeting, cite it as [#meetingId].
Put citations in the sentences they support.

Question: {question}

Material:

{context}"#
    )
}

pub fn parse_citations(answer: &str, segments: &[Segment]) -> Vec<Citation> {
    let mut out = Vec::new();
    let chars: Vec<char> = answer.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(end) = chars[i + 1..].iter().position(|c| *c == ']') {
                let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                if let Some(id) = inner.strip_prefix('#') {
                    if let Ok(meeting_id) = id.trim().parse::<i64>() {
                        out.push(Citation {
                            start_ms: None,
                            meeting_id: Some(meeting_id),
                            text: inner,
                        });
                    }
                } else if let Some(ms) = stamp_to_ms(&inner) {
                    let text = segments
                        .iter()
                        .min_by_key(|s| (s.start_ms as i64 - ms).abs())
                        .filter(|s| (s.start_ms as i64 - ms).abs() < 15_000)
                        .map(|s| s.text.clone())
                        .unwrap_or_else(|| inner.clone());
                    out.push(Citation {
                        start_ms: Some(ms),
                        meeting_id: None,
                        text,
                    });
                }
                i += end + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn stamp_to_ms(stamp: &str) -> Option<i64> {
    let (m, s) = stamp.trim().split_once(':')?;
    let mins: i64 = m.parse().ok()?;
    let secs: i64 = s.parse().ok()?;
    if !(0..60).contains(&secs) {
        return None;
    }
    Some((mins * 60 + secs) * 1000)
}

pub fn brief_prompt(customer: &str, rollup: &str, last_summary: &str, tasks: &str) -> String {
    format!(
        r#"Write a one-page brief for the note-taker before their next conversation with "{customer}".
Markdown sections: ## Where things stand, ## Open tasks, ## Worth raising.
Use only the material below. Do not invent status. Under 250 words.

Rollup:
{rollup}

Latest meeting:
{last_summary}

Open tasks:
{tasks}
"#
    )
}

pub fn export_markdown(
    meeting: &MeetingDetail,
    summary: Option<&str>,
    tasks: &[TaskRow],
) -> String {
    let mut out = format!("# {}\n\n", meeting.title);
    out.push_str(&format!(
        "_{}_\n\n",
        chrono::DateTime::from_timestamp_millis(meeting.started_at_ms)
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_default()
    ));
    out.push_str("## Notes\n\n");
    out.push_str(meeting.notes.as_deref().unwrap_or("_None_"));
    out.push_str("\n\n## Summary\n\n");
    out.push_str(summary.unwrap_or("_None_"));
    if !tasks.is_empty() {
        out.push_str("\n\n## Tasks\n\n");
        for task in tasks {
            let mark = if task.status == "done" { "x" } else { " " };
            out.push_str(&format!(
                "- [{mark}] {} — {}\n",
                task.title,
                task.owner_label()
            ));
        }
    }
    out.push_str("\n## Transcript\n\n");
    if meeting.segments.is_empty() {
        out.push_str("_None_\n");
    } else {
        out.push_str(&summary::transcript_text(
            &meeting.segments,
            &meeting.renames,
        ));
    }
    out
}

pub fn vocabulary_prompt(vocabulary: &str) -> String {
    let terms: Vec<&str> = vocabulary
        .split([',', '\n'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(40)
        .collect();
    if terms.is_empty() {
        return String::new();
    }
    let joined = terms.join(", ");
    let joined = if joined.chars().count() > 240 {
        joined.chars().take(240).collect()
    } else {
        joined
    };
    format!("Terms: {joined}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_zoom_vtt() {
        let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:04.000\n<v Alice>We should ship Friday\n\n00:01:02.500 --> 00:01:05.000\nThanks\n";
        let lines = parse_vtt(vtt);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].speaker, "Alice");
        assert_eq!(lines[0].text, "We should ship Friday");
        assert_eq!(lines[0].start_ms, 1000);
        assert_eq!(lines[1].start_ms, 62_500);
    }

    #[test]
    fn parses_task_json_with_preamble() {
        let raw = "Sure.\n{\"items\":[{\"title\":\"Send the deck\",\"owner\":\"Me\",\"due\":\"2026-12-12\",\"startMs\":1500,\"quote\":\"I'll send it\"}]}";
        let tasks = parse_tasks(raw).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Send the deck");
        assert!(tasks[0].due_ms.is_some());
    }

    #[test]
    fn citations_match_a_nearby_segment() {
        let answer = "They agreed on Friday [1:02].";
        let segments = vec![Segment {
            id: 1,
            source: "system".into(),
            start_ms: 62_000,
            end_ms: 64_000,
            text: "Let's ship Friday".into(),
            speaker: Some("Ada".into()),
            kind: "speech".into(),
            deleted: false,
        }];
        let cites = parse_citations(answer, &segments);
        assert_eq!(cites.len(), 1);
        assert_eq!(cites[0].text, "Let's ship Friday");
    }
}
