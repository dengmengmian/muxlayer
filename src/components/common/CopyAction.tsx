import { Copy } from "lucide-react";
import { toast } from "@/components/common/Toast";
import { Button, IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";

/// 复制按钮。写不进剪贴板要说出来，不能让用户以为复制好了。
export function CopyAction({
  text,
  label,
  iconOnly = false,
}: {
  text: string;
  label: string;
  iconOnly?: boolean;
}) {
  const { t } = useI18n();
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      toast("success", t("gw.copied"));
    } catch {
      toast("error", t("gw.copy_failed"));
    }
  };
  if (iconOnly) {
    return <IconButton label={label} icon={Copy} onClick={() => void copy()} />;
  }
  return (
    <Button onClick={() => void copy()}>
      <Copy aria-hidden="true" className="h-3.5 w-3.5" />
      {label}
    </Button>
  );
}
