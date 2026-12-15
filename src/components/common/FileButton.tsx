import { useRef } from "react";
import { Button } from "@/components/ui";

/// 选文件的按钮。同一个文件连选两次也要触发，所以每次选完清空。
export function FileButton({
  label,
  accept,
  onPick,
  disabled,
}: {
  label: string;
  accept: string;
  onPick: (file: File) => void | Promise<void>;
  disabled?: boolean;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  return (
    <>
      <Button disabled={disabled} onClick={() => inputRef.current?.click()}>
        {label}
      </Button>
      <input
        ref={inputRef}
        type="file"
        accept={accept}
        aria-label={label}
        tabIndex={-1}
        className="hidden"
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = "";
          if (file) void onPick(file);
        }}
      />
    </>
  );
}
