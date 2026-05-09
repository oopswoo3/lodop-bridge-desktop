import { useState } from 'react'
import { Plus } from 'lucide-react'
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

        {/* WebView 剪贴板权限在不同机器上不稳定，收藏弹窗统一保留手输入口，避免展示失败率高的按钮。 */}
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
        </div>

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
