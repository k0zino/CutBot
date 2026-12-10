/**
 * Values that live in module-level lookup tables and are translated at their
 * use sites (`t(TABLE[key])`), so they never appear as `t('…')` call sites.
 */
export const EN_TABLES: Record<string, string> = {
  // navigation rail
  '工程': 'Projects',
  '剪辑': 'Edit',
  '字幕': 'Subtitles',
  '音频': 'Audio',
  '技能': 'Skills',

  // cover dialog validation and conflicts
  '请输入 1–18 个字符的单行标题。': 'Enter a single-line title of 1–18 characters.',
  '请输入图片描述。': 'Enter an image prompt.',
  '工程已更新。关闭面板，重新读取工程后再制作封面。':
    'The project changed. Close this panel, re-read the project, then build the cover.',

  // dialogue quality report
  '近黑画面': 'Near-black frames',
  '低音量': 'Low volume',

  // audio library
  '所有类型': 'All types',
  '配乐': 'Music',
  '音效': 'Sound effect',

  // sample project assets
  '金锭': 'Gold ingot',
  '钻石': 'Diamond',
  '铁锭': 'Iron ingot',

  // project states
  '有成片': 'With export',
  '草稿': 'Draft',
  '未完成': 'Incomplete',

  // prompt purposes
  '剪辑技能': 'Editing skill',
  '通用': 'General',
  '剪辑方案': 'Cut plan',
  '字幕校对': 'Subtitle proofread',

  // title positions
  '上方': 'top',
  '中间': 'centre',
  '下方': 'bottom',

  // engine purposes
  '多轨剪辑与成片导出': 'Multi-track editing and export',
  '动效与合成': 'Motion and compositing',
  '图层封面': 'Layered covers',
  '媒体编解码': 'Media codecs',
  '成片校验': 'Export verification',

  // engine status and source
  '未配置': 'Not configured',
  '未检查连接': 'Connection not checked',
  '已连通': 'Reachable',
  '未连通': 'Unreachable',
  '未找到 CLI': 'CLI not found',
  'CLI 无法运行': 'CLI not runnable',
  '仅 Flatpak': 'Flatpak only',
  '手动指定': 'Manual override',
  '系统安装目录': 'System install',
  '工作区': 'Workspace',

  // model console and service dialog
  '请用一句话介绍你自己。': 'Introduce yourself in one sentence.',
  '自定义 · OpenAI 兼容': 'Custom · OpenAI compatible',

  // handoff hints
  '在 Premiere Pro 中选择「文件 → 导入」。XML 引用原位置的素材，搬迁时需要重连。':
    'In Premiere Pro choose File → Import. The XML references media in place, so relink after moving it.',
  '在 After Effects 中打开 AEP。导出前会回读合成与图层，并列出转换限制。':
    'Open the AEP in After Effects. The export re-reads compositions and layers and lists conversion limits.',
  '把已渲染的片头作为透明素材导入 After Effects。': 'Import the rendered title into After Effects as alpha media.',
  '把上次导出的成片导入剪映专业版或 CapCut，作为一个独立视频素材。':
    'Import the last exported film into CapCut as a standalone clip.',

  // operation actors
  '人工': 'Human',
  '系统': 'System',

  // media kinds (音频 is shared with the rail label above)
  '视频': 'Video',
  '图片': 'Image',

  // transcription languages
  '自动识别': 'Auto detect',
  '中文': 'Chinese',
  '英语': 'English',
  '日语': 'Japanese',
  '韩语': 'Korean',
  '西班牙语': 'Spanish',
  '法语': 'French',
  '德语': 'German',

  // assistant turn kinds
  '剪辑助手': 'Editing assistant',
  '剪辑要求': 'Editing brief',
  '技能草稿': 'Skill draft',
  '画面建议': 'Shot suggestions',
};
