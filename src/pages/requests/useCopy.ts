import { toast } from "@/components/common/Toast";
import { useI18n } from "@/lib/i18n";

export function useCopy() {
  const { t } = useI18n();
  return async (text: string): Promise<boolean> => {
    try {
      await navigator.clipboard.writeText(text);
      toast("success", t("req.copied"));
      return true;
    } catch {
      toast("error", t("req.copy_failed"));
      return false;
    }
  };
}
