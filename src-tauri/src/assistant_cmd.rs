//! IPC for the meeting assistant: calendar, accounts, tasks, questions,
//! export, and the follow-up the user reviews before anything is sent.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::asr::Segment;
use crate::assistant::{self, Citation};
use crate::calendar::{self, ExternalLink};
use crate::commands::dispatch_summary;
use crate::connect::{self, AccountStatus, PublishedFollowUp};
use crate::db::{FollowUpDraftRow, LazyDb, TaskRow};
use crate::summary;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInfo {
    pub name: String,
    pub body: String,
    pub builtin: bool,
    pub customized: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskAnswer {
    pub answer: String,
    pub citations: Vec<CitationDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CitationDto {
    pub start_ms: Option<i64>,
    pub meeting_id: Option<i64>,
    pub text: String,
}

impl From<Citation> for CitationDto {
    fn from(c: Citation) -> Self {
        Self {
            start_ms: c.start_ms,
            meeting_id: c.meeting_id,
            text: c.text,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpView {
    pub subject: String,
    pub body: String,
    pub emails: Vec<String>,
    pub saved: Option<FollowUpDraftRow>,
}

fn resolve_template(
    db: &crate::db::Db,
    meeting_template: Option<&str>,
    settings: &crate::settings::AppSettings,
) -> String {
    let name = meeting_template
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| settings.active_template.clone())
        .unwrap_or_else(|| "General".into());
    if let Ok(Some(body)) = db.summary_template_body(&name) {
        if !body.trim().is_empty() {
            return body;
        }
    }
    if name == "General" {
        if let Some(body) = settings.summary_template.clone() {
            if !body.trim().is_empty() {
                return body;
            }
        }
    }
    summary::builtin_template(&name)
        .unwrap_or(summary::DEFAULT_TEMPLATE)
        .to_string()
}

#[tauri::command]
pub fn list_upcoming(db: State<'_, Arc<LazyDb>>) -> Result<Vec<ExternalLink>, String> {
    calendar::upcoming(true, &db.get_settings())
}

#[tauri::command]
pub fn account_status(db: State<'_, Arc<LazyDb>>) -> AccountStatus {
    connect::account_status(&db.get_settings())
}

#[tauri::command]
pub fn connect_google(db: State<'_, Arc<LazyDb>>) -> Result<String, String> {
    connect::connect_google(&db.get_settings())
}

#[tauri::command]
pub fn connect_zoom(db: State<'_, Arc<LazyDb>>) -> Result<String, String> {
    connect::connect_zoom(&db.get_settings())
}

#[tauri::command]
pub fn disconnect_account(provider: String) -> Result<(), String> {
    connect::disconnect(&provider)
}

#[tauri::command]
pub fn set_zoom_client_secret(secret: String) -> Result<(), String> {
    connect::set_zoom_secret(&secret)
}

#[tauri::command]
pub fn list_summary_templates(db: State<'_, Arc<LazyDb>>) -> Result<Vec<TemplateInfo>, String> {
    let settings = db.get_settings();
    let custom = db.list_custom_templates()?;
    let mut out = Vec::new();
    for name in summary::builtin_template_names() {
        let saved = custom.iter().find(|(n, _)| n == name);
        let body = if *name == "General" {
            settings
                .summary_template
                .clone()
                .or_else(|| saved.map(|(_, b)| b.clone()))
                .unwrap_or_else(|| summary::DEFAULT_TEMPLATE.to_string())
        } else if let Some((_, body)) = saved {
            body.clone()
        } else {
            summary::builtin_template(name)
                .unwrap_or(summary::DEFAULT_TEMPLATE)
                .to_string()
        };
        let customized =
            (*name == "General" && settings.summary_template.is_some()) || saved.is_some();
        out.push(TemplateInfo {
            name: (*name).to_string(),
            body,
            builtin: true,
            customized,
        });
    }
    for (name, body) in custom {
        if summary::builtin_template(&name).is_some() {
            continue;
        }
        out.push(TemplateInfo {
            name,
            body,
            builtin: false,
            customized: true,
        });
    }
    Ok(out)
}

#[tauri::command]
pub fn save_summary_template(
    db: State<'_, Arc<LazyDb>>,
    name: String,
    body: String,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("template name cannot be empty".into());
    }
    if name == "General" {
        let mut settings = db.get_settings();
        let builtin = summary::DEFAULT_TEMPLATE.trim();
        settings.summary_template = if body.trim() == builtin {
            None
        } else {
            Some(body)
        };
        return db.set_settings(&settings);
    }
    db.upsert_summary_template(name, &body)
}

#[tauri::command]
pub fn reset_summary_template(db: State<'_, Arc<LazyDb>>, name: String) -> Result<(), String> {
    if name == "General" {
        let mut settings = db.get_settings();
        settings.summary_template = None;
        db.set_settings(&settings)?;
    }
    db.delete_summary_template(&name)
}

#[tauri::command]
pub fn set_meeting_template(
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
    name: Option<String>,
) -> Result<(), String> {
    let name = name.and_then(|n| {
        let n = n.trim().to_string();
        if n.is_empty() {
            None
        } else {
            Some(n)
        }
    });
    db.set_meeting_template(meeting_id, name.as_deref())
}

#[tauri::command]
pub fn list_meeting_tasks(
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
) -> Result<Vec<TaskRow>, String> {
    db.list_tasks_for_meeting(meeting_id)
}

#[tauri::command]
pub fn list_customer_tasks(
    db: State<'_, Arc<LazyDb>>,
    customer_id: i64,
) -> Result<Vec<TaskRow>, String> {
    db.list_tasks_for_customer(customer_id)
}

#[tauri::command]
pub fn set_task_status(
    db: State<'_, Arc<LazyDb>>,
    task_id: i64,
    status: String,
) -> Result<(), String> {
    match status.as_str() {
        "suggested" | "open" | "done" => db.set_task_status(task_id, &status),
        _ => Err("status must be suggested, open, or done".into()),
    }
}

#[tauri::command]
pub async fn ask_meeting(
    app: AppHandle,
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
    question: String,
) -> Result<AskAnswer, String> {
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err("ask a question first".into());
    }
    let meeting = db.get_meeting(meeting_id)?;
    let transcript = summary::transcript_text(&meeting.segments, &meeting.renames);
    let prompt = assistant::ask_prompt(&question, &transcript);
    let settings = db.get_settings();
    let (answer, _) = dispatch_summary(app, settings, prompt, None, Box::new(|_, _| {})).await?;
    let citations = assistant::parse_citations(&answer, &meeting.segments);
    Ok(AskAnswer {
        answer,
        citations: citations.into_iter().map(CitationDto::from).collect(),
    })
}

#[tauri::command]
pub async fn ask_customer(
    app: AppHandle,
    db: State<'_, Arc<LazyDb>>,
    customer_id: i64,
    question: String,
) -> Result<AskAnswer, String> {
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err("ask a question first".into());
    }
    let (name, rollup, last, tasks) = db.customer_brief_bits(customer_id)?;
    let context = format!(
        "Customer: {name}\n\nRollup:\n{rollup}\n\nLatest meeting summary:\n{last}\n\nOpen tasks:\n{tasks}"
    );
    let prompt = assistant::ask_prompt(&question, &context);
    let settings = db.get_settings();
    let (answer, _) = dispatch_summary(app, settings, prompt, None, Box::new(|_, _| {})).await?;
    let citations = assistant::parse_citations(&answer, &[]);
    Ok(AskAnswer {
        answer,
        citations: citations.into_iter().map(CitationDto::from).collect(),
    })
}

#[tauri::command]
pub async fn draft_follow_up(
    app: AppHandle,
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
) -> Result<FollowUpView, String> {
    let meeting = db.get_meeting(meeting_id)?;
    let summary = db.latest_summary(meeting_id)?.unwrap_or_default();
    let tasks = db.list_tasks_for_meeting(meeting_id)?;
    let task_text = tasks
        .iter()
        .filter(|t| t.status != "suggested")
        .map(|t| format!("- {} ({})", t.title, t.owner_label()))
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = assistant::follow_up_prompt(
        &meeting.title,
        &summary,
        meeting.notes.as_deref().unwrap_or("(none)"),
        if task_text.is_empty() {
            "(none)"
        } else {
            &task_text
        },
    );
    let settings = db.get_settings();
    let (raw, _) = dispatch_summary(app, settings, prompt, None, Box::new(|_, _| {})).await?;
    let (subject, body) = assistant::parse_follow_up(&raw);
    db.save_follow_up(meeting_id, &subject, &body, None, None, None)?;
    let link = db.meeting_external(meeting_id)?;
    Ok(FollowUpView {
        subject,
        body,
        emails: link.attendee_emails,
        saved: db.follow_up(meeting_id)?,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn publish_follow_up(
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
    subject: String,
    body: String,
    emails: Vec<String>,
    create_doc: bool,
    schedule_zoom: bool,
    start_ms: Option<i64>,
) -> Result<PublishedFollowUp, String> {
    let settings = db.get_settings();
    let published = connect::publish_follow_up(
        &settings,
        &subject,
        &body,
        &emails,
        create_doc,
        schedule_zoom,
        start_ms,
    )?;
    db.save_follow_up(
        meeting_id,
        &subject,
        &body,
        published.doc_url.as_deref(),
        published.gmail_draft_id.as_deref(),
        published.zoom_join_url.as_deref(),
    )?;
    Ok(published)
}

#[tauri::command]
pub fn export_meeting_markdown(
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
    path: String,
) -> Result<(), String> {
    let meeting = db.get_meeting(meeting_id)?;
    let summary = db.latest_summary(meeting_id)?;
    let tasks = db.list_tasks_for_meeting(meeting_id)?;
    let md = assistant::export_markdown(&meeting, summary.as_deref(), &tasks);
    std::fs::write(&path, md).map_err(|e| format!("cannot write {path}: {e}"))
}

#[tauri::command]
pub async fn customer_brief(
    app: AppHandle,
    db: State<'_, Arc<LazyDb>>,
    customer_id: i64,
) -> Result<String, String> {
    let (name, rollup, last, tasks) = db.customer_brief_bits(customer_id)?;
    let prompt = assistant::brief_prompt(&name, &rollup, &last, &tasks);
    let settings = db.get_settings();
    let (text, _) = dispatch_summary(app, settings, prompt, None, Box::new(|_, _| {})).await?;
    Ok(text)
}

#[tauri::command]
pub fn import_cloud_transcript(
    db: State<'_, Arc<LazyDb>>,
    meeting_id: i64,
    replace: bool,
) -> Result<String, String> {
    let meeting = db.get_meeting(meeting_id)?;
    if !meeting.segments.is_empty() && !replace {
        return Err(
            "This meeting already has a transcript. Confirm to swap in the cloud transcript."
                .into(),
        );
    }
    let settings = db.get_settings();
    let link = db.meeting_external(meeting_id)?;
    let (source, lines) = if let Some(id) = link.zoom_meeting_id.clone() {
        ("zoom", connect::zoom_transcript(&settings, &id)?)
    } else if let Some(code) = link.meet_code.clone() {
        ("google_meet", connect::meet_transcript(&settings, &code)?)
    } else {
        return Err("This meeting is not linked to a Zoom recording or a Google Meet code.".into());
    };
    let segments = lines_to_segments(&lines);
    db.replace_segments(meeting_id, &segments)?;
    db.set_transcript_source(meeting_id, source)?;
    db.set_meeting_asr_model(meeting_id, source)?;
    Ok(source.into())
}

#[tauri::command]
pub fn import_cloud_meeting(db: State<'_, Arc<LazyDb>>, link: ExternalLink) -> Result<i64, String> {
    let settings = db.get_settings();
    let title = link
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Imported meeting".into());
    let started = if link.start_ms > 0 {
        link.start_ms
    } else {
        chrono::Utc::now().timestamp_millis()
    };
    let id = db.insert_imported_meeting(&title, started)?;
    db.upsert_external(id, &link, None, None)?;
    let (source, lines) = if let Some(zoom_id) = link.zoom_meeting_id.clone() {
        ("zoom", connect::zoom_transcript(&settings, &zoom_id)?)
    } else if let Some(code) = link.meet_code.clone() {
        ("google_meet", connect::meet_transcript(&settings, &code)?)
    } else {
        return Err("That event has no Zoom recording id or Google Meet code to import.".into());
    };
    db.replace_segments(id, &lines_to_segments(&lines))?;
    db.set_transcript_source(id, source)?;
    db.set_meeting_asr_model(id, source)?;
    Ok(id)
}

fn lines_to_segments(lines: &[assistant::CloudLine]) -> Vec<Segment> {
    lines
        .iter()
        .map(|line| Segment {
            id: 0,
            source: "system".into(),
            start_ms: line.start_ms,
            end_ms: line.end_ms.max(line.start_ms),
            text: line.text.clone(),
            speaker: Some(line.speaker.clone()),
            kind: "speech".into(),
            deleted: false,
        })
        .collect()
}

/// Used by `summarize_meeting` so the template picker and the private notes
/// both reach the model.
pub(crate) fn template_for(
    db: &crate::db::Db,
    meeting_template: Option<&str>,
    settings: &crate::settings::AppSettings,
) -> String {
    resolve_template(db, meeting_template, settings)
}
