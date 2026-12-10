//! Upcoming meetings from EventKit, merged with Google Calendar and Zoom.
//!
//! EventKit is the zero-setup path: it reads whatever Calendar.app already
//! syncs, and it never enrolls a voice. Google and Zoom fill in emails and
//! the join link when those accounts are connected. A calendar name is only
//! a speaker *candidate* until the user confirms a persona.

use std::sync::Mutex;
use std::time::Duration;

use objc2::runtime::Bool;
use objc2::AllocAnyThread;
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEvent, EKEventStore, EKParticipant};
use objc2_foundation::{NSDate, NSError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::connect;

const MATCH_WINDOW_MS: i64 = 2 * 60 * 1000;
/// Attach a recording to an event that started recently or starts soon.
const ATTACH_BEFORE_MS: i64 = 15 * 60 * 1000;
const ATTACH_AFTER_MS: i64 = 45 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExternalLink {
    pub title: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub eventkit_id: Option<String>,
    pub google_event_id: Option<String>,
    pub zoom_meeting_id: Option<String>,
    pub zoom_uuid: Option<String>,
    pub meet_code: Option<String>,
    pub join_url: Option<String>,
    pub attendees: Vec<String>,
    pub attendee_emails: Vec<String>,
}

/// Pull a Meet code or Zoom meeting id out of a join URL.
pub fn annotate_url(url: &str, link: &mut ExternalLink) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    if link.join_url.is_none() {
        link.join_url = Some(url.to_string());
    }
    if link.meet_code.is_none() {
        link.meet_code = meet_code(url);
    }
    if link.zoom_meeting_id.is_none() {
        link.zoom_meeting_id = zoom_meeting_id(url);
    }
}

fn meet_code(url: &str) -> Option<String> {
    let marker = "meet.google.com/";
    let rest = url.split(marker).nth(1)?;
    let code = rest
        .split(['?', '/', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if code.contains('-') && code.len() >= 5 {
        Some(code)
    } else {
        None
    }
}

fn zoom_meeting_id(url: &str) -> Option<String> {
    let rest = url.split("/j/").nth(1)?;
    let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if id.len() >= 9 {
        Some(id)
    } else {
        None
    }
}

/// True when two records are the same call. Used to keep EventKit, Google,
/// and Zoom from showing up as three meetings.
pub fn same_meeting(a: &ExternalLink, b: &ExternalLink) -> bool {
    if both_eq(&a.zoom_meeting_id, &b.zoom_meeting_id) {
        return true;
    }
    if both_eq(&a.google_event_id, &b.google_event_id) {
        return true;
    }
    if both_eq(&a.eventkit_id, &b.eventkit_id) {
        return true;
    }
    if both_eq(&a.meet_code, &b.meet_code) {
        return true;
    }
    let close = (a.start_ms - b.start_ms).abs() <= MATCH_WINDOW_MS && a.start_ms > 0;
    if !close {
        return false;
    }
    let ta = norm_title(a.title.as_deref());
    let tb = norm_title(b.title.as_deref());
    if !ta.is_empty() && ta == tb {
        return true;
    }
    url_contains_zoom(a, b) || url_contains_zoom(b, a)
}

fn both_eq(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => !a.is_empty() && a == b,
        _ => false,
    }
}

fn norm_title(title: Option<&str>) -> String {
    title.unwrap_or("").trim().to_lowercase()
}

fn url_contains_zoom(host: &ExternalLink, other: &ExternalLink) -> bool {
    let Some(id) = other.zoom_meeting_id.as_deref() else {
        return false;
    };
    host.join_url.as_deref().is_some_and(|url| url.contains(id))
}

fn merge_into(dst: &mut ExternalLink, src: ExternalLink) {
    if dst.title.as_deref().unwrap_or("").trim().is_empty() {
        dst.title = src.title;
    }
    if dst.start_ms == 0 {
        dst.start_ms = src.start_ms;
    }
    if dst.end_ms == 0 {
        dst.end_ms = src.end_ms;
    }
    take(&mut dst.eventkit_id, src.eventkit_id);
    take(&mut dst.google_event_id, src.google_event_id);
    take(&mut dst.zoom_meeting_id, src.zoom_meeting_id);
    take(&mut dst.zoom_uuid, src.zoom_uuid);
    take(&mut dst.meet_code, src.meet_code);
    take(&mut dst.join_url, src.join_url);
    for name in src.attendees {
        if !dst.attendees.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            dst.attendees.push(name);
        }
    }
    for email in src.attendee_emails {
        if !dst
            .attendee_emails
            .iter()
            .any(|e| e.eq_ignore_ascii_case(&email))
        {
            dst.attendee_emails.push(email);
        }
    }
}

fn take(dst: &mut Option<String>, src: Option<String>) {
    if dst.as_deref().unwrap_or("").is_empty() {
        if let Some(src) = src.filter(|s| !s.is_empty()) {
            *dst = Some(src);
        }
    }
}

pub fn merge_upcoming(base: Vec<ExternalLink>, extra: Vec<ExternalLink>) -> Vec<ExternalLink> {
    let mut out = base;
    for item in extra {
        if let Some(existing) = out.iter_mut().find(|e| same_meeting(e, &item)) {
            merge_into(existing, item);
        } else {
            out.push(item);
        }
    }
    out.sort_by_key(|e| e.start_ms);
    out
}

fn calendar_status() -> EKAuthorizationStatus {
    unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) }
}

fn full_access() -> bool {
    calendar_status() == EKAuthorizationStatus::FullAccess
}

fn request_full_access() -> bool {
    if full_access() {
        return true;
    }
    if calendar_status() == EKAuthorizationStatus::Denied
        || calendar_status() == EKAuthorizationStatus::Restricted
    {
        return false;
    }
    let store = unsafe { EKEventStore::init(EKEventStore::alloc()) };
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let block = block2::RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        let _ = tx.send(granted.as_bool());
    });
    unsafe {
        store.requestFullAccessToEventsWithCompletion(
            &*block as *const block2::DynBlock<dyn Fn(Bool, *mut NSError)> as *mut _,
        );
    }
    let granted = rx.recv_timeout(Duration::from_secs(120)).unwrap_or(false);
    // The block must outlive the callback.
    drop(block);
    granted && full_access() || granted
}

/// Events from an hour ago through the next two days. `request` shows the
/// system prompt when access has never been decided. The reminder thread
/// passes `false` so launch never raises a dialog.
pub fn eventkit_events(request: bool) -> Result<Vec<ExternalLink>, String> {
    if request {
        if !request_full_access() && !full_access() {
            return Err(
                "Calendar access is off. Allow LilNotes under System Settings → Privacy & Security → Calendars."
                    .into(),
            );
        }
    } else if !full_access() {
        return Ok(Vec::new());
    }
    let store = unsafe { EKEventStore::init(EKEventStore::alloc()) };
    let start = NSDate::dateWithTimeIntervalSinceNow(-60.0 * 60.0);
    let end = NSDate::dateWithTimeIntervalSinceNow(60.0 * 60.0 * 48.0);
    let predicate =
        unsafe { store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None) };
    let events = unsafe { store.eventsMatchingPredicate(&predicate) };
    let mut out = Vec::new();
    for event in events.iter() {
        if let Some(link) = event_to_link(&event) {
            out.push(link);
        }
    }
    out.sort_by_key(|e| e.start_ms);
    Ok(out)
}

fn event_to_link(event: &EKEvent) -> Option<ExternalLink> {
    let title = unsafe { event.title() }.to_string();
    let start_ms = (unsafe { event.startDate() }.timeIntervalSince1970() * 1000.0) as i64;
    let end_ms = (unsafe { event.endDate() }.timeIntervalSince1970() * 1000.0) as i64;
    let mut link = ExternalLink {
        title: Some(title).filter(|t| !t.trim().is_empty()),
        start_ms,
        end_ms,
        eventkit_id: unsafe { event.eventIdentifier() }.map(|s| s.to_string()),
        ..ExternalLink::default()
    };
    if let Some(url) = unsafe { event.URL() } {
        if let Some(abs) = url.absoluteString() {
            annotate_url(&abs.to_string(), &mut link);
        }
    }
    if let Some(loc) = unsafe { event.location() } {
        annotate_url(&loc.to_string(), &mut link);
    }
    if let Some(notes) = unsafe { event.notes() } {
        annotate_url(&notes.to_string(), &mut link);
    }
    if let Some(people) = unsafe { event.attendees() } {
        for person in people.iter() {
            push_participant(&person, &mut link);
        }
    }
    Some(link)
}

fn push_participant(person: &EKParticipant, link: &mut ExternalLink) {
    if let Some(name) = unsafe { person.name() } {
        let name = name.to_string();
        if !name.trim().is_empty()
            && !link
                .attendees
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name.trim()))
        {
            link.attendees.push(name.trim().to_string());
        }
    }
    let url = unsafe { person.URL() };
    if let Some(abs) = url.absoluteString() {
        let abs = abs.to_string();
        if let Some(email) = abs.strip_prefix("mailto:") {
            let email = email.split('?').next().unwrap_or(email).to_string();
            if !email.is_empty()
                && !link
                    .attendee_emails
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&email))
            {
                link.attendee_emails.push(email);
            }
        }
    }
}

/// EventKit, then Google, then Zoom, collapsed into one row per call.
pub fn upcoming(
    request_calendar: bool,
    settings: &crate::settings::AppSettings,
) -> Result<Vec<ExternalLink>, String> {
    let local = eventkit_events(request_calendar)?;
    let google = connect::google_upcoming(settings).unwrap_or_default();
    let zoom = connect::zoom_upcoming(settings).unwrap_or_default();
    Ok(merge_upcoming(merge_upcoming(local, google), zoom))
}

/// The event a recording that started at `started_ms` belongs to, if one is
/// close. Does not prompt for Calendar access.
pub fn event_near(
    started_ms: i64,
    settings: &crate::settings::AppSettings,
) -> Result<Option<ExternalLink>, String> {
    let events = upcoming(false, settings)?;
    let mut best: Option<ExternalLink> = None;
    let mut best_delta = i64::MAX;
    for event in events {
        if event.start_ms == 0 {
            continue;
        }
        let delta = started_ms - event.start_ms;
        if !(-ATTACH_BEFORE_MS..=ATTACH_AFTER_MS).contains(&delta) {
            continue;
        }
        let abs = delta.abs();
        if abs < best_delta {
            best_delta = abs;
            best = Some(event);
        }
    }
    Ok(best)
}

static NOTIFIED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Once a minute, emit `calendar:soon` for an event starting within 90
/// seconds. Skips the prompt when Calendar access has not been granted.
pub fn spawn_reminder(app: AppHandle) {
    std::thread::Builder::new()
        .name("calendar-reminder".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(45));
            let Ok(events) = eventkit_events(false) else {
                continue;
            };
            let now = chrono::Utc::now().timestamp_millis();
            let mut seen = NOTIFIED.lock().unwrap();
            for event in events {
                let id = event
                    .eventkit_id
                    .clone()
                    .or_else(|| event.google_event_id.clone())
                    .unwrap_or_else(|| {
                        format!(
                            "{}:{}",
                            event.start_ms,
                            event.title.as_deref().unwrap_or("")
                        )
                    });
                let until = event.start_ms - now;
                if (0..90_000).contains(&until) && !seen.iter().any(|s| s == &id) {
                    seen.push(id);
                    let _ = app.emit_to("main", "calendar:soon", &event);
                }
            }
            if seen.len() > 200 {
                seen.drain(0..100);
            }
        })
        .expect("failed to spawn calendar reminder");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(title: &str, start: i64) -> ExternalLink {
        ExternalLink {
            title: Some(title.into()),
            start_ms: start,
            ..ExternalLink::default()
        }
    }

    #[test]
    fn parses_meet_and_zoom_urls() {
        let mut link = ExternalLink::default();
        annotate_url("https://meet.google.com/abc-defg-hij?authuser=0", &mut link);
        assert_eq!(link.meet_code.as_deref(), Some("abc-defg-hij"));
        annotate_url("https://zoom.us/j/12345678901?pwd=x", &mut link);
        assert_eq!(link.zoom_meeting_id.as_deref(), Some("12345678901"));
    }

    #[test]
    fn merges_eventkit_with_zoom_by_join_url() {
        let mut local = link("Acme weekly", 1_000_000);
        local.join_url = Some("https://zoom.us/j/12345678901".into());
        let mut zoom = link("Acme weekly", 1_000_000);
        zoom.zoom_meeting_id = Some("12345678901".into());
        zoom.attendee_emails = vec!["a@acme.test".into()];
        let merged = merge_upcoming(vec![local], vec![zoom]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].zoom_meeting_id.as_deref(), Some("12345678901"));
        assert_eq!(merged[0].attendee_emails, vec!["a@acme.test".to_string()]);
    }

    #[test]
    fn keeps_unrelated_events() {
        let merged = merge_upcoming(
            vec![link("Standup", 1_000)],
            vec![link("Interview", 9_000_000)],
        );
        assert_eq!(merged.len(), 2);
    }
}
