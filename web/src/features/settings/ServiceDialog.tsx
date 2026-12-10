import { useEffect, useState, type FormEvent } from 'react';
import { Plus, Trash2 } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { CheckLabel, Field } from '@/components/ui/surfaces';
import { useApp, useLocked } from '@/store/app';
import { toast } from '@/store/ui';
import { changeServices } from './servicesApi';
import { SERVICE_PRESETS, type ServiceItem } from './servicesModel';
import { t } from '@/lib/i18n';

interface ModelRow {
  key: number;
  name: string;
  vision: boolean;
  /** Only the row added by the button takes focus. */
  focus?: boolean;
}

const PRESET_OPTIONS: [string, string][] = [
  ['go', 'OpenCode Go'],
  ['openai', 'OpenAI'],
  ['anthropic', 'Anthropic'],
  ['gemini', 'Google Gemini'],
  ['custom', '自定义 · OpenAI 兼容'],
];

let nextRowKey = 1;

export function ServiceDialog({
  open,
  editing,
  onOpenChange,
}: {
  open: boolean;
  editing: ServiceItem | null;
  onOpenChange: (open: boolean) => void;
}) {
  const busyDialog = useApp(state => state.busyDialog);
  const locked = useLocked();
  const [preset, setPreset] = useState('go');
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [urlLocked, setUrlLocked] = useState(false);
  const [key, setKey] = useState('');
  const [rows, setRows] = useState<ModelRow[]>([]);

  function applyPreset(value: string) {
    const chosen = SERVICE_PRESETS[value] ?? SERVICE_PRESETS.custom;
    setPreset(value);
    setName(chosen.name);
    setUrl(chosen.url);
    setUrlLocked(!!chosen.url);
    setKey('');
    setRows([{ key: nextRowKey++, name: chosen.model, vision: !!chosen.model }]);
  }

  // A new target starts from a clean form; closing always drops the key.
  useEffect(() => {
    if (!open) {
      setKey('');
      return;
    }
    useApp.getState().notice('serviceStatus');
    if (editing) {
      setPreset('go');
      setName('');
      setUrl('');
      setUrlLocked(false);
      setKey('');
      setRows(editing.models.map(model => ({ key: nextRowKey++, name: model.name, vision: model.vision })));
    } else {
      applyPreset('go');
    }
  }, [open, editing]);

  function addRow() {
    setRows(current => [...current, { key: nextRowKey++, name: '', vision: false, focus: true }]);
  }

  function removeRow(rowKey: number) {
    if (rows.length <= 1) {
      toast('服务至少需要一个模型');
      return;
    }
    setRows(current => current.filter(row => row.key !== rowKey));
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    const models = rows.map(row => ({ name: row.name.trim(), vision: row.vision }));
    const change = editing
      ? { action: editing.imported ? 'imported_models' : 'models', id: editing.id, models }
      : {
          action: 'add',
          config: {
            name: name.trim(),
            url: url.trim(),
            protocol: (SERVICE_PRESETS[preset] ?? SERVICE_PRESETS.custom).protocol,
            models,
          },
          key,
        };
    if (await changeServices(change, true)) onOpenChange(false);
  }

  return (
    <Modal
      id="serviceDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busyDialog === 'serviceDialog'}
      size="lg"
      title={<span id="serviceHeading">{editing ? `${editing.name}${t(' · 管理模型')}` : t('添加模型服务')}</span>}
      footer={
        <Button type="submit" form="serviceForm" variant="primary" data-lock disabled={locked}>
          {t('保存')}
        </Button>
      }
    >
      <form id="serviceForm" autoComplete="off" className="grid gap-3" onSubmit={submit}>
        <div id="serviceFields" hidden={!!editing} className="grid gap-3">
          <Field label={t('服务')} htmlFor="servicePreset">
            <select
              id="servicePreset"
              value={preset}
              onChange={event => applyPreset(event.target.value)}
            >
              {PRESET_OPTIONS.map(([value, rawLabel]) => (
                <option key={value} value={value}>
                  {t(rawLabel)}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t('名称')} htmlFor="serviceName">
            <input id="serviceName" value={name} maxLength={64} onChange={event => setName(event.target.value)} />
          </Field>
          <Field label={t('接口地址')} htmlFor="serviceUrl">
            <input
              id="serviceUrl"
              type="url"
              value={url}
              placeholder="https://…/v1"
              readOnly={urlLocked}
              onChange={event => setUrl(event.target.value)}
            />
          </Field>
          <Field label={t('API 密钥')} htmlFor="serviceKey">
            <input
              id="serviceKey"
              type="password"
              autoComplete="new-password"
              value={key}
              placeholder={t('本机服务可留空')}
              onChange={event => setKey(event.target.value)}
            />
          </Field>
          <p className="text-[11px] leading-relaxed text-fg-3">
            {t('保存在你的系统用户目录中，单独存放，不加密。删除服务会一并删除这份密钥。')}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <h3 className="text-[13px] font-semibold text-fg">{t('可选模型')}</h3>
          <Button
            id="addModel"
            variant="default"
            size="sm"
            className="ml-auto"
            icon={<Plus className="size-3.5" aria-hidden="true" />}
            onClick={addRow}
          >
            {t('添加模型')}
          </Button>
        </div>

        <div id="serviceModels" className="grid gap-2">
          {rows.map(row => (
            <div key={row.key} className="flex items-center gap-2">
              <input
                value={row.name}
                maxLength={200}
                placeholder={t('模型 ID')}
                required
                aria-label={t('模型 ID')}
                autoFocus={row.focus}
                className="min-w-0 flex-1"
                onChange={event =>
                  setRows(current =>
                    current.map(item => (item.key === row.key ? { ...item, name: event.target.value } : item)),
                  )
                }
              />
              <CheckLabel
                className="flex-none"
                checked={row.vision}
                onChange={event =>
                  setRows(current =>
                    current.map(item =>
                      item.key === row.key ? { ...item, vision: event.target.checked } : item,
                    ),
                  )
                }
              >
                {t('可看图')}
              </CheckLabel>
              <IconButton label={t('移除模型')} onClick={() => removeRow(row.key)}>
                <Trash2 className="size-4" aria-hidden="true" />
              </IconButton>
            </div>
          ))}
        </div>

        <p className="text-[11px] leading-relaxed text-fg-3">
          {t('填写服务商提供的模型 ID。只给支持图片输入的模型勾选「可看图」，这样剪辑时才能选它。')}
        </p>
        <Notice slot="serviceStatus" />
      </form>
    </Modal>
  );
}
