import { Field, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";

export function parsePort(value: string) {
  return /^[1-9]\d{0,4}$/.test(value) && Number(value) <= 65535
    ? Number(value)
    : null;
}

export function LocalProxyPort({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  const { t } = useI18n();
  const invalid = parsePort(value) === null;
  return (
    <Field
      label={t("net.settings.port_number")}
      hint={t("net.settings.port_hint")}
      error={invalid ? t("net.validation.port_range") : null}
    >
      {({ id, describedBy }) => (
        <input
          id={id}
          className="form-input max-w-[156px] text-right font-mono"
          aria-invalid={invalid}
          aria-describedby={describedBy}
          inputMode="numeric"
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}

export function PortConflict({
  port,
  address,
}: {
  port: number;
  address?: string | null;
}) {
  const { t } = useI18n();
  if (!address || address.endsWith(":0") || address.endsWith(":" + port))
    return null;
  return (
    <Notice tone="warn">
      {t("net.settings.port_conflict", { port, address })}
    </Notice>
  );
}
