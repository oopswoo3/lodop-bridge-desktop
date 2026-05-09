import { useState } from 'react'
import { Clipboard, Plus } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

interface AddFavoriteDialogProps {
  loading: boolean
  onConfirm: (ip: string) => Promise<void> | void
  onCancel: () => void
}

export default function AddFavoriteDialog({
  loading,
  onConfirm,
  onCancel,
}: AddFavoriteDialogProps) {
  const [ip, setIp] = useState('')
  const [pasteError, setPasteError] = useState('')

  const handlePaste = async () => {
    // Tauri/WebView 下不保证始终拿得到剪贴板权限，先做能力检测，失败时给明确提示。
    if (typeof navigator === 'undefined' || typeof navigator.clipboard?.readText !== 'function') {
      setPasteError('当前环境不支持读取剪贴板，请手动粘贴。')
      return
    }

    try {
      const text = await navigator.clipboard.readText()
      setIp(text.trim())
      setPasteError('')
    } catch {
      // 浏览器剪贴板权限失败时给出就地提示，避免用户不知道图标为什么没反应。
      setPasteError('无法读取剪贴板，请手动粘贴。')
    }
  }

  return (
    <div
      className="fixed inset-0 z-[130] flex items-center justify-center overflow-hidden bg-slate-900/35 p-4 cursor-pointer"
      onClick={onCancel}
    >
      <div
        className="w-full max-w-md max-h-full overflow-y-auto rounded-2xl border border-[color:var(--bridge-border)] bg-white p-4 shadow-[0_24px_52px_-30px_rgba(15,23,42,0.6)] cursor-default"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="mb-3">
          <h3 className="text-base font-bold text-slate-900">新增收藏</h3>
          <p className="mt-1 text-xs text-slate-500">输入要收藏的主机 IP，端口固定为 8000。</p>
        </div>

        <div className="flex items-center gap-2">
          <Input
            value={ip}
            onChange={(event) => setIp(event.target.value)}
            placeholder="例如 10.202.116.23"
            className="h-9 rounded-lg border-[color:var(--bridge-border)] bg-white text-sm font-mono"
            autoFocus
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                void onConfirm(ip)
              }
            }}
          />
          <Button
            type="button"
            variant="outline"
            onClick={() => void handlePaste()}
            disabled={loading}
            className="h-9 w-9 rounded-lg border-[color:var(--bridge-border)] bg-white p-0 text-slate-700 hover:bg-slate-50"
            aria-label="从剪贴板粘贴 IP"
            title="粘贴"
          >
            <Clipboard className="h-4 w-4" />
          </Button>
        </div>

        {pasteError ? <p className="mt-2 text-xs text-rose-600">{pasteError}</p> : null}

        <div className="mt-4 flex justify-end gap-2">
          <Button
            variant="outline"
            onClick={onCancel}
            disabled={loading}
            className="h-8 rounded-lg border-[color:var(--bridge-border)] bg-white text-slate-700 hover:bg-slate-50"
          >
            取消
          </Button>
          <Button
            onClick={() => void onConfirm(ip)}
            disabled={loading}
            className="h-8 rounded-lg bg-[color:var(--bridge-primary)] text-white hover:brightness-110"
          >
            {loading ? '保存中...' : (
              <>
                <Plus className="mr-1.5 h-4 w-4" />
                新增
              </>
            )}
          </Button>
        </div>
      </div>
    </div>
  )
}
