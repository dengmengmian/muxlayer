import { useId } from "react";
import type { Place } from "./model";
import { usePlaceText } from "./usePlaceText";

/// 勾选写到哪些地方。默认一个都不勾，由用户自己选。
export function PlacePicker({
  label,
  places,
  selected,
  onChange,
  error,
  noteOf,
}: {
  label: string;
  places: Place[];
  selected: string[];
  onChange: (keys: string[]) => void;
  error?: string | null;
  noteOf?: (place: Place) => string | null;
}) {
  const placeText = usePlaceText();
  const errorId = useId();
  const toggle = (key: string) =>
    onChange(
      selected.includes(key)
        ? selected.filter((item) => item !== key)
        : [...selected, key]
    );
  return (
    <fieldset aria-describedby={error ? errorId : undefined}>
      <legend className="mb-1.5 font-semibold">{label}</legend>
      <div className="flex flex-col gap-1">
        {places.map((place) => {
          const note = noteOf?.(place);
          return (
            <label
              key={place.key}
              className="flex min-w-0 items-center gap-2 rounded-md px-1 py-0.5 hover:bg-hover"
            >
              <input
                type="checkbox"
                checked={selected.includes(place.key)}
                onChange={() => toggle(place.key)}
                className="accent-accent"
              />
              <span className="min-w-0 [overflow-wrap:anywhere]">
                {placeText(place)}
              </span>
              {note && (
                <span className="text-xs text-text-secondary">{note}</span>
              )}
            </label>
          );
        })}
      </div>
      {error && (
        <p id={errorId} className="mt-1 text-xs text-error">
          {error}
        </p>
      )}
    </fieldset>
  );
}
