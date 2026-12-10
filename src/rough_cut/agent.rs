//! Model-facing views. Persisted evidence, operation records and HTTP responses
//! remain complete. Never drop creative information to shorten the write receipt.
use super::*;

fn context(e: &Evidence) -> Value {
    let sources: Vec<_> = e.sources.iter().map(|s| {
        let mut item = json!({"name":s.name, "frames":s.frames, "width":s.width,
            "height":s.height, "has_audio":s.has_audio});
        if s.width > 0 {
            item["sample_frames"] = json!(s.sample_frames);
            if !s.motion_frames.is_empty() { item["motion_frames"] = json!(s.motion_frames); }
            if s.shots.is_empty() {
                item["scan_failed"] = json!(true);
            } else if s.shots.len() > 1 {
                item["cuts"] = json!(s.shots.iter().skip(1).map(|c| c.in_frame).collect::<Vec<_>>());
            }
        }
        item
    }).collect();
    let mut view = json!({"status":"awaiting_proposal", "run_id":e.run_id, "expected_revision":e.expected_revision,
        "name":e.name, "brief":e.brief, "frame_rate":e.frame_rate, "sources":sources});
    view["encoding"]=json!(e.encoding);
    if let Some(lock)=&e.required {view["required"]=json!(lock);}
    if let Some(q)=&e.required_quote {view["required_quote"]=json!(q);}
    if let Some(target) = e.target { view["target"] = json!(target); }
    if let Some(text) = &e.dialogue { view["dialogue"] = json!(text); }
    if !e.skills.is_empty() { view["skills"] = json!(e.skills.iter().map(|s|&s.draft).collect::<Vec<_>>()); }
    if let Some(r) = &e.review {
        view["review"] = json!({"original":r.original,"frames":r.frames,"sample_frames":r.sample_frames,
            "local":r.local,"focus":r.focus});
        if let Some(text) = &r.dialogue { view["review"]["dialogue"] = json!(text); }
    }
    view
}

pub async fn reply(state: &AppState, id: Uuid, run: Run, full: bool) -> anyhow::Result<Value> {
    if full { return Ok(serde_json::to_value(run)?); }
    let status = if matches!(run, Run::Reviewed {..}) { "reviewed" } else { "pending_confirmation" };
    Ok(match run {
        Run::AwaitingProposal {evidence} => context(&evidence),
        Run::PendingConfirmation {plan} | Run::Reviewed {plan} => json!({
            "status":status,"run_id":id,"expected_revision":plan.evidence.expected_revision,
            "duration_frames":plan.duration_frames,"width":plan.edit.output.width,"height":plan.edit.output.height
        }),
        Run::Verified {project} => {
            let mut view = json!({"status":"verified","project_id":project.id,"revision":project.revision});
            let ops = state.store.operations(project.id).await?;
            if let Some(op) = ops.iter().rev().find(|op| op.kind==KIND && op.payload["run_id"]==json!(id)) {
                if !op.payload["delivery_check"].is_null() {
                    view["delivery_verified"]=json!(true);
                }
                view["verified_revision"] = json!(op.revision);
                if let Some(q) = op.payload.get("quality") {
                    view["export_checks"] = json!({"decoded_frames":q["decoded_frames"],
                        "width":op.payload["output"]["width"],"height":op.payload["output"]["height"],
                        "warnings":q["local"].as_array().map_or(0, Vec::len),
                        "unchanged":q["unchanged"]});
                }
            }
            view
        }
    })
}

// A batch costs one MCP round trip. Preserve the single-frame JPEG and map
// byte-identical images to all their frame numbers instead of sending copies.
pub async fn images(state: &AppState, id: Uuid, source: usize, frames: &[i64],detail:Option<Detail>) -> anyhow::Result<Value> {
    let bytes = inspect_frames(state,id,source,frames,detail).await?;
    let groups = group_identical(frames,bytes);
    let mut content = Vec::new();
    for (numbers,jpg) in groups {
        if frames.len()>1 {
            content.push(json!({"type":"text","text":format!("{source}:{}",json!(numbers))}));
        }
        content.push(json!({"type":"image","mimeType":"image/jpeg","data":STANDARD.encode(jpg)}));
    }
    Ok(Value::Array(content))
}
