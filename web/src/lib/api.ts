import { t } from './i18n';
import type { Project } from './types';

/**
 * Every code the harness can return, in the words the operator should read.
 * Keeping this in one place is what stops an unmapped English internal message
 * from reaching the console. `{revision}` is filled from `current_revision`.
 */
const errorMessages: Record<string, string> = {
  data_busy: '另一个操作正在写入本机工程，请等它结束后再试。',
  project_not_found: '找不到这个工程，可能已被删除。',
  project_not_ready: '这个工程还没有通过成片验收，暂时不能修改。',
  revision_conflict: '工程已更新到 R{revision}，本次没有写入。请重新检查工程后再操作。',
  native_conflict: '原生工程已变化，或该图层不再支持直接编辑。请重新读取后再试。',
  edit_recovery_required: '这个工程有一次未完成的提交，需要先恢复备份。关闭原生工程后运行 cutbot-harness recover-edit。',
  audio_in_use: '还有工程在用这段音频，不能删除。',
  service_invalid: '设置内容无效，请检查后重试。',
  invalid_media: '素材无法使用，请检查文件格式和内容。',
  assistant_input: '助手输入无效。',
  assistant_stale: '对话已被更新，请重新发送。',
  assistant_reply: '模型回复无法使用，请重试或换一个模型。',
  assistant_provider: '模型服务调用失败，请检查模型配置。',
  edit_ops_invalid: '剪辑批次格式无效。',
  edit_confirmation_required: '请先保存并关闭原生工程，再确认执行。',
  edit_adapter_unavailable: '这个工程的时间线不支持通用剪辑批次。',
  edit_native_conflict: '原生时间线在准备期间被保存过，请重新读取后再提交。',
  edit_key_conflict: '这个幂等键已经用于另一份批次。',
  edit_timeout: '原生编辑器没有在限定时间内完成准备。',
  rough_cut_delivery: '成片没有满足锁定的交付条件。',
  rough_cut_input: '粗剪输入无效。',
  rough_cut_capability: '所选模型不支持这类规划，请换一个模型。',
  rough_cut_invalid_plan: '剪辑方案未通过校验，时间线没有变化。',
  rough_cut_truncated: '模型输出被截断，请重试或换一个模型。',
  rough_cut_invalid_review: '审片意见格式无效。',
  rough_cut_missing: '找不到这个粗剪任务。',
  rough_cut_confirmation_required: '请先试听并确认，再导出。',
  rough_cut_unattended_blocked: '本次方案无法自动执行',
  rough_cut_already_planned: '这个工程已经有一份待确认的方案。',
  rough_cut_source_changed: '素材在规划后被替换过，请重新生成方案。',
  rough_cut_drift: '工程在规划后被改动过，请重新读取后再确认。',
  rough_cut_render_failed: '成片渲染或验收失败，旧版本保持不变。',
  rough_cut_provider_failed: '模型服务调用失败。',
  prompt_missing: '找不到这条提示词。',
  prompt_conflict: '提示词已被更新到 R{revision}，请重新读取。',
  prompt_invalid: '提示词内容无效。',
  skill_selection: '技能选择无效。',
  prompt_full: '提示词库已满。',
  asr_unconfigured: '本机没有配置 Whisper，无法转写。',
  subtitle_source_invalid: '音视频文件无法用于转写。',
  subtitle_busy: '已有转写在进行，请等它结束。',
  subtitle_full: '字幕审阅数量已达上限。',
  subtitle_missing: '找不到这份字幕审阅。',
  subtitle_conflict: '字幕已更新到 R{revision}，请重新读取。',
  subtitle_invalid: '字幕内容无效。',
  subtitle_storage: '字幕保存失败。',
  subtitle_media: '音频无法处理，可能过长或格式不支持。',
  subtitle_speaker_invalid: '说话人设置有问题：名字不能为空、颜色要选一个。',
  subtitle_part_invalid: '分段设置有问题：标题不能为空，时间不能重叠或超出音轨。',
  subtitle_export_failed: '导出失败：请选一条有效的本地视频，并确认每段都在时间范围内。',
  subtitle_diarize_failed: '本机说话人分离没跑成功，请检查模型和命令。',
  asr_timeout: '本机转写超时。',
  asr_failed: '本机转写失败。',
  cover_invalid: '封面参数无效。',
  cover_missing: '找不到这个封面。',
  cover_conflict: '封面已更新到 R{revision}，请重新读取。',
  cover_unavailable: '没有可用的封面编辑器。',
  cover_image_provider: '没有配置可用的生图模型。',
  cover_generation_failed: '底图生成失败。',
  cover_storage: '封面保存失败。',
  cover_unverified: '封面没有通过检查，旧版本保持不变。',
  motion_plan_changed: '动效方案已变化，请重新查看方案后再确认。',
  live_unavailable: '当前环境不支持 FilmCraft 会话镜像。',
  live_startup: 'FilmCraft 会话没有在限定时间内启动。',
  live_occupied: '已经有一个 FilmCraft 会话在运行。',
  live_stale_copy: '预览副本已落后于工程版本，请重新开始会话。',
  live_closed: 'FilmCraft 会话已关闭。',
  live_switched: 'FilmCraft 切换了工程，会话已停止。',
  live_frame_unavailable: '暂时取不到 Program 画面。',
  live_no_receipt: 'FilmCraft 没有返回可用的状态。',
  live_seek_outside: '定位位置超出时间线。',
  live_sequence_changed: '活动序列已变化，请重新读取。',
  rollback_confirmation_required: '请先保存并关闭原生工程，再回退。',
  rollback_not_older: '只能回退到更早的版本。',
  rollback_no_snapshot: '这个版本没有保留清单快照，请回退到更近的版本。',
  rollback_unrestorable: '这个版本无法安全回退，请查看提示后再试。',
  rollback_native_conflict: '有文件与已登记的版本不一致，可能被原生编辑器保存过；没有覆盖。',
  engine_timeout: '引擎命令超时，已中止。工程保持不变。',
  engine_unavailable: '无法启动剪辑引擎，请检查安装。',
  engine_failed: '引擎命令执行失败，详情见本机终端输出。',
};

/** Codes whose server message names the specific file, range or check that failed. */
const detailedCodes = new Set([
  'rollback_unrestorable',
  'rollback_native_conflict',
  'rollback_no_snapshot',
  'rough_cut_delivery',
  'rough_cut_invalid_plan',
  'rough_cut_drift',
  'rough_cut_render_failed',
  'rough_cut_unattended_blocked',
  'cover_unverified',
  'engine_failed',
  'engine_timeout',
  'subtitle_media',
  'edit_native_conflict',
  'invalid_media',
]);

export class ApiError extends Error {
  readonly status: number;
  readonly code?: string;
  readonly currentRevision?: number;
  readonly detail?: string;

  constructor(message: string, status: number, code?: string, currentRevision?: number, detail?: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.currentRevision = currentRevision;
    this.detail = detail;
  }
}

interface ErrorBody {
  code?: string;
  error?: string;
  current_revision?: number;
}

function describeError(body: ErrorBody | null, status: number): string {
  const code = body?.code;
  if (code && Object.hasOwn(errorMessages, code)) {
    const message = errorMessages[code].replace('{revision}', String(body?.current_revision ?? '?'));
    return detailedCodes.has(code) && body?.error ? `${message}（${body.error}）` : message;
  }
  return body?.error || `请求失败（HTTP ${status}）`;
}

export async function api<T>(path: string, options?: RequestInit): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, options);
  } catch {
    throw new ApiError('无法连接本机 CutBot。', 0);
  }
  if (response.status === 204) return null as T;
  const body = (await response.json().catch(() => null)) as ErrorBody | null;
  if (!response.ok) {
    throw new ApiError(describeError(body, response.status), response.status, body?.code, body?.current_revision, body?.error);
  }
  return body as T;
}

export const post = <T>(path: string, body?: unknown): Promise<T> =>
  api<T>(
    path,
    body === undefined
      ? { method: 'POST' }
      : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
  );

export const jsonRequest = <T>(path: string, method: string, body: unknown): Promise<T> =>
  api<T>(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

export const projectUrl = (project: { id: string }, path: string): string => `/api/projects/${project.id}/${path}`;
export const projectRootUrl = (project: { id: string }): string => `/api/projects/${project.id}`;

/** Convenience for components that hold a full project. */
export type ProjectRef = Pick<Project, 'id'>;

export function errorMessage(error: unknown): string {
  return t(error instanceof Error ? error.message : String(error));
}

export function errorCode(error: unknown): string | undefined {
  return error instanceof ApiError ? error.code : undefined;
}
