//! A requirement binds the confirmed edit, its clock and immutable sources.
//! Dialogue is verified structurally. Interpreting the words requires a listener.
use super::*;
use selection::{clean,Sound};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ending {
    text: String,
    min_ms: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    source: usize,
    in_frame: i64,
    out_frame: i64,
    quote: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    duration_ms: Option<i64>,
    end_title: Option<Ending>,
    #[serde(default)]
    keep_voice: Vec<Line>,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Check {
    pub key: String,
    // Indices match keep_voice. These are positions on the *output* clock.
    pub voice_starts: Vec<i64>,
    pub end_title_frames: Option<i64>,
}

fn bad(msg:&'static str) -> anyhow::Error { RoughCutError::Delivery(msg).into() }

pub(super) fn validate(d:&Delivery, rate:RationalRate, sources:&[Source]) -> anyhow::Result<()> {
    if let Some(ms)=d.duration_ms {
        if !(1..=MAX_SECONDS*1000).contains(&ms)
            || rate.frames_for_ticks(ticks_for_millis(ms)?).is_err() {
            return Err(bad("精确时长须在 180 秒内且恰好落在整帧上，请调整帧率或时长"));
        }
    }
    if let Some(t)=&d.end_title {
        if !clean(&t.text,40) || !(1..=d.duration_ms.unwrap_or(MAX_SECONDS*1000)).contains(&t.min_ms) {
            return Err(bad("请检查片尾原文和最短显示时长"));
        }
    }
    if d.keep_voice.len()>12 {return Err(bad("最多保护 12 段台词"));}
    for line in &d.keep_voice {
        let s=line.source.checked_sub(1).and_then(|i|sources.get(i));
        if s.is_none_or(|s| !s.has_audio || line.out_frame>s.frames)
            || !clean(&line.quote,240) || line.in_frame<0 || line.out_frame<=line.in_frame {
            return Err(bad("受保护台词的原声素材、文字或范围无效"));
        }
    }
    Ok(())
}

pub(super) fn merge(e:&Evidence, edit:&mut Selection) -> anyhow::Result<()> {
    let mut d=edit.delivery.take().unwrap_or_default();
    if let Some(lock)=&e.required {
        if lock.duration_ms.is_some() {
            if d.duration_ms.is_some() && d.duration_ms!=lock.duration_ms {
                return Err(bad("不能更改已锁定的精确时长"));
            }
            d.duration_ms=lock.duration_ms;
        }
        if let Some(t)=&lock.end_title {
            if d.end_title.as_ref().is_some_and(|v|v.text!=t.text || v.min_ms<t.min_ms) {
                return Err(bad("不能减弱已锁定的片尾条件"));
            }
            d.end_title.get_or_insert_with(||t.clone());
        }
        for line in &lock.keep_voice {
            if !d.keep_voice.contains(line) { d.keep_voice.push(line.clone()); }
        }
    }
    if let Some(q)=&e.required_quote {
        if !d.keep_voice.iter().any(|l|l.quote==*q) {
            return Err(bad("方案未定位指定台词，请开启听写或在要求中给出原声范围"));
        }
    }
    validate(&d,e.frame_rate,&e.sources)?;
    edit.delivery=(d!=Delivery::default()).then_some(d);
    Ok(())
}

// Find a complete, contiguous appearance in A1. A source cut is allowed
// only if both source time and playback time continue without a gap.
fn locate(line: &Line, voice: &[Sound]) -> Option<i64> {
    for (i, cue) in voice.iter().enumerate() {
        if cue.source != line.source || !(cue.in_frame..cue.out_frame).contains(&line.in_frame) {
            continue;
        }
        let start = cue.start_frame + line.in_frame - cue.in_frame;
        let mut end = cue.out_frame;
        for next in &voice[i + 1..] {
            if end >= line.out_frame || next.source != line.source || next.in_frame != end
                || next.start_frame != start + end - line.in_frame {
                break;
            }
            end = next.out_frame;
        }
        if end >= line.out_frame { return Some(start); }
    }
    None
}

pub(super) fn preflight(e:&Evidence, edit:&Selection, frames:i64) -> anyhow::Result<Option<Check>> {
    let mut normalized=edit.clone();
    merge(e,&mut normalized)?;
    if normalized.delivery!=edit.delivery {return Err(bad("交付条件已变，请重新生成方案"));}
    let Some(d)=&edit.delivery else {return Ok(None)};
    if let Some(ms)=d.duration_ms {
        if e.frame_rate.ticks_for_frames(frames)?!=ticks_for_millis(ms)? {
            return Err(bad("成片时长与交付条件不符"));
        }
    }
    let mut end_title_frames=None;
    if let Some(end)=&d.end_title {
        let t=edit.titles.last().filter(|t|t.text==end.text && t.end_frame==frames)
            .ok_or_else(||bad("片尾文字必须逐字吻合，并保持到最后一帧"))?;
        let held=t.end_frame-t.start_frame;
        if e.frame_rate.ticks_for_frames(held)?<ticks_for_millis(end.min_ms)? {
            return Err(bad("片尾文字连续显示时间不足"));
        }
        end_title_frames=Some(held);
    }
    let voices=edit.voices(&e.sources);
    let voice_starts=d.keep_voice.iter().map(|l|locate(l,&voices)
        .ok_or_else(||bad("受保护原声被截断或移除，请在旁白轨连续保留整段原话"))).collect::<anyhow::Result<Vec<_>>>()?;
    let key=format!("{:x}",Sha256::digest(serde_json::to_vec(&(e,edit))?));
    Ok(Some(Check{key,voice_starts,end_title_frames}))
}

// MP4 edit lists may truncate sub-millisecond tails at fractional rates.
// Allow that only when it preserves both hard conditions. The native and
// decoded frame counts and media rate have already been checked exactly.
pub(super) fn verify_clock(actual:i64, frames:i64, rate:RationalRate, d:&Delivery, check:&Check) -> anyhow::Result<()> {
    let planned = rate.ticks_for_frames(frames)?;
    let rounded = ticks_for_millis(crate::time::floor_millis_for_ticks(planned)?)?;
    if actual != planned && (actual < rounded || actual > planned || d.duration_ms.is_some()) {
        return Err(bad("MP4 画面时钟与确认的时间线不一致"));
    }
    if let Some(title) = &d.end_title {
        let held = check.end_title_frames.ok_or_else(||bad("未核对片尾"))?;
        let start = rate.ticks_for_frames(frames-held)?;
        if actual-start < ticks_for_millis(title.min_ms)? {
            return Err(bad("MP4 片尾显示时间不足，请提前一帧显示"));
        }
    }
    Ok(())
}

// Whisper segment boundaries are approximate. Compare only segments that
// overlap the protected line in the mix. A mismatch requests a listen.
pub(super) fn unmatched_lines(
    delivery: &Delivery, check: &Check, speech: &whisper::Speech, rate: RationalRate,
) -> anyhow::Result<Vec<(usize, i64)>> {
    fn normalized(text: &str) -> String {
        text.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect()
    }

    let mut unmatched = Vec::new();
    for (i, line) in delivery.keep_voice.iter().enumerate() {
        let frame = check.voice_starts[i];
        let start = rate.ticks_for_frames(frame)?;
        let end = rate.ticks_for_frames(frame + line.out_frame - line.in_frame)?;
        let mut heard = String::new();
        for segment in &speech.transcription {
            let from = ticks_for_millis(segment.offsets.from.clamp(0, MAX_SECONDS * 1000))?;
            let to = ticks_for_millis(segment.offsets.to.clamp(0, MAX_SECONDS * 1000))?;
            if from < to && from < end && start < to {
                heard.push_str(&normalized(&segment.text));
            }
        }
        let expected = normalized(&line.quote);
        if expected.is_empty() || !heard.contains(&expected) {
            unmatched.push((i, frame));
        }
    }
    Ok(unmatched)
}

pub async fn audition(state:&AppState,id:Uuid,index:usize) -> anyhow::Result<Vec<u8>> {
    let dir=root(state).join(id.to_string());
    let plan=read_plan(&dir,id).await?.ok_or(RoughCutError::Missing)?;
    let line=plan.edit.delivery.as_ref().and_then(|d|d.keep_voice.get(index)).ok_or(RoughCutError::Missing)?;
    let s=&plan.evidence.sources[line.source-1];
    let ext=extension(&s.name).ok_or(RoughCutError::SourceChanged)?;
    let path=source_path(&dir,line.source,ext);
    if verified_hash(&path).await?!=s.sha256 {return Err(RoughCutError::SourceChanged.into());}
    let r=plan.evidence.frame_rate;
    let sample=|frame:i64|frame*i64::from(r.den)*48000/i64::from(r.num);
    let filter=format!("aresample=48000:async=1:first_pts=0,atrim=start_sample={}:end_sample={},asetpts=PTS-STARTPTS",
        sample(line.in_frame),sample(line.out_frame));
    let out=timeout(Duration::from_secs(45),crate::adapters::process::headless(&state.config.ffmpeg)
        .args(["-v","error","-protocol_whitelist","file","-format_whitelist","mov,mp3,wav","-i"]).arg(path)
        .args(["-map","0:a:0","-ac","1","-af",&filter,"-f","wav","pipe:1"]).output()).await??;
    if !out.status.success() || out.stdout.len()<100 { return Err(bad("无法试听该段原声")); }
    Ok(out.stdout)
}

pub(super) fn schema() -> Value {
    let ms=json!({"type":"integer","minimum":1,"maximum":180000});
    json!({"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,
        "required":["duration_ms","end_title","keep_voice"],"properties":{
            "duration_ms":{"anyOf":[ms,{"type":"null"}]},
            "end_title":{"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,
                "required":["text","min_ms"],"properties":{"text":{"type":"string"},"min_ms":ms}}]},
            "keep_voice":{"type":"array","maxItems":12,"items":{"type":"object","additionalProperties":false,
                "required":["source","in_frame","out_frame","quote"],"properties":{
                    "source":{"type":"integer"},"in_frame":{"type":"integer"},
                    "out_frame":{"type":"integer"},"quote":{"type":"string"}}}}
        }}]})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mix_must_contain_the_words_near_their_protected_position() {
        let words = Line {source:1, in_frame:0, out_frame:24, quote:"开始预订".into()};
        let delivery = Delivery {keep_voice:vec![words.clone(), words], ..Delivery::default()};
        let check = Check {key:String::new(), voice_starts:vec![0,24], end_title_frames:None};
        let speech = serde_json::from_value(json!({"result":{"language":"zh"},"transcription":[
            {"text":"开始，", "offsets":{"from":0,"to":500}},
            {"text":"预订。", "offsets":{"from":500,"to":1000}}
        ]})).unwrap();
        assert_eq!(unmatched_lines(&delivery,&check,&speech,RationalRate::per_second(24)).unwrap(),vec![(1,24)]);
    }

    #[test]
    fn muxer_rounding_cannot_weaken_title_or_duration() {
        let rate=RationalRate{num:30000,den:1001};
        let mut d=Delivery::default();
        let check=Check{key:String::new(),end_title_frames:Some(30),voice_starts:vec![]};
        let t=ticks_for_millis(1601).unwrap();
        assert!(verify_clock(t,48,rate,&d,&check).is_ok());
        d.end_title=Some(Ending{text:"片尾".into(),min_ms:1001});
        assert!(verify_clock(t,48,rate,&d,&check).is_err());
        d.duration_ms=Some(2002);
        assert!(verify_clock(ticks_for_millis(2001).unwrap(),60,rate,&d,&check).is_err());
    }

    #[test]
    fn both_clocks_must_be_continuous() {
        let line=Line{source:1,in_frame:2,out_frame:22,quote:"保留".into()};
        let mut cues=vec![Sound{source:1,in_frame:0,out_frame:10,start_frame:3,gain_db:0},
            Sound{source:1,in_frame:10,out_frame:30,start_frame:13,gain_db:-12}];
        assert_eq!(locate(&line,&cues),Some(5));
        cues[1].start_frame=14;
        assert!(locate(&line,&cues).is_none());
        cues[1].start_frame=13;
        cues[1].in_frame=11;
        assert!(locate(&line,&cues).is_none());
    }
}
