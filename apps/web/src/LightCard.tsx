import {
  Check,
  ChevronDown,
  Lightbulb,
  LoaderCircle,
  Pencil,
  Sun,
  X,
} from "lucide-react";
import { memo, useId, useRef, useState } from "react";
import type { CSSProperties, FormEvent } from "react";
import { HexColorInput, HexColorPicker } from "react-colorful";
import type { LightPatch, LightState, Rgb } from "./api";
import type { LightView } from "./light-store";

const colors = [
  { name: "Peach", hex: "#ffad77" },
  { name: "Rose", hex: "#f97d9c" },
  { name: "Lilac", hex: "#b69cff" },
  { name: "Sky", hex: "#76b8ff" },
  { name: "Mint", hex: "#82d6bb" },
];

function toHex(rgb: Rgb) {
  return `#${[rgb.red, rgb.green, rgb.blue].map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

function fromHex(hex: string): Rgb {
  const value = Number.parseInt(hex.slice(1), 16);
  return {
    red: (value >> 16) & 255,
    green: (value >> 8) & 255,
    blue: value & 255,
  };
}

function currentColor(state: LightState | null) {
  if (state?.rgb) return toHex(state.rgb);
  const fraction = Math.max(
    0,
    Math.min(1, ((state?.temperature ?? 3000) - 2200) / 4300),
  );
  const channels = [
    255 - fraction * 52,
    184 + fraction * 43,
    109 + fraction * 146,
  ];
  return `rgb(${channels.map(Math.round).join(" ")})`;
}

type Props = {
  light: LightView;
  reachable: boolean;
  onChange(id: string, patch: LightPatch, urgent?: boolean): void;
  onRename(id: string, name: string): void;
};

export const LightCard = memo(function LightCard({
  light,
  reachable,
  onChange,
  onRename,
}: Props) {
  const { device, state, name, pending, error } = light;
  const controlsDisabled =
    !reachable || device.availability !== "online" || !state;
  const lit = !controlsDisabled && state?.power === true;
  const availability =
    !reachable || device.availability === "unknown"
      ? "Unknown"
      : device.availability === "online"
        ? "Online"
        : "Offline";

  const caps = device.info?.capabilities;
  const brightness = caps?.brightness ?? state?.brightness != null;
  const color = caps?.rgb ?? state?.rgb != null;
  const white = caps?.tunable_white === true;
  const whiteRange = caps?.temperature_range ?? { min: 2700, max: 6500 };
  const minBrightness = caps?.min_brightness ?? 1;

  const [nameDraft, setNameDraft] = useState<string | null>(null);
  const [mode, setMode] = useState<"color" | "white" | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const pickerButton = useRef<HTMLButtonElement>(null);
  const id = useId();
  const activeMode = !color
    ? "white"
    : !white
      ? "color"
      : (mode ?? (state?.rgb ? "color" : "white"));
  const hex = state?.rgb ? toHex(state.rgb) : colors[0].hex;
  const accent = currentColor(state);

  function rename(event: FormEvent) {
    event.preventDefault();
    if (!nameDraft?.trim()) return;
    onRename(device.id, nameDraft);
    setNameDraft(null);
  }

  function updateColor(value: string) {
    if (!controlsDisabled && /^#[\da-f]{6}$/i.test(value)) {
      onChange(device.id, { rgb: fromHex(value) });
    }
  }

  return (
    <article
      className="light-card"
      aria-labelledby={`${id}-heading`}
      data-lit={lit}
      style={{ "--light-color": accent } as CSSProperties}
    >
      <header className="light-header">
        <div className="light-icon" aria-hidden="true">
          <Lightbulb size={24} strokeWidth={1.8} />
        </div>
        <div className="light-heading">
          <div className="light-title">
            <h2 id={`${id}-heading`}>{name}</h2>
            <button
              type="button"
              className="icon-button rename-button"
              aria-label={`Rename ${name}`}
              disabled={!reachable}
              onClick={() => setNameDraft(device.name ?? name)}
            >
              <Pencil size={15} strokeWidth={1.8} />
            </button>
          </div>
          <div className="light-status">
            <span
              className="status-dot"
              data-status={availability.toLowerCase()}
            />
            {availability}
            {pending && (
              <span className="pending">
                <LoaderCircle size={12} /> Updating
              </span>
            )}
          </div>
        </div>
        <button
          type="button"
          className="power-switch"
          role="switch"
          aria-checked={Boolean(state?.power)}
          aria-label={`${name} power`}
          disabled={controlsDisabled}
          onClick={() => onChange(device.id, { power: !state?.power }, true)}
        >
          <span />
        </button>
      </header>

      {nameDraft !== null && (
        <form className="rename-form" onSubmit={rename}>
          <input
            aria-label="Light name"
            autoFocus
            maxLength={100}
            value={nameDraft}
            onChange={(event) => setNameDraft(event.target.value)}
          />
          <button
            type="submit"
            className="icon-button save-name"
            aria-label="Save name"
            disabled={!reachable || !nameDraft.trim()}
          >
            <Check size={19} />
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="Cancel renaming"
            onClick={() => setNameDraft(null)}
          >
            <X size={19} />
          </button>
        </form>
      )}

      {(brightness || color || white) && (
        <div className="light-controls">
          {brightness && (
            <div className="control">
              <div className="control-label">
                <label htmlFor={`${id}-brightness`}>
                  <Sun size={16} /> Brightness
                </label>
                <output htmlFor={`${id}-brightness`}>
                  {state?.brightness == null ? "—" : `${state.brightness}%`}
                </output>
              </div>
              <LightRange
                id={`${id}-brightness`}
                label={`${name} brightness`}
                value={state?.brightness}
                min={Math.min(minBrightness, 99)}
                max={100}
                disabled={controlsDisabled || minBrightness >= 100}
                onChange={(brightness) => onChange(device.id, { brightness })}
              />
            </div>
          )}

          {(color || white) && (
            <div className="color-control">
              <div className="color-control-header">
                <span>
                  {activeMode === "color" ? "Light color" : "White temperature"}
                </span>
                {color && white && (
                  <div
                    className="mode-select"
                    role="group"
                    aria-label={`${name} light mode`}
                  >
                    <button
                      type="button"
                      aria-pressed={activeMode === "color"}
                      onClick={() => setMode("color")}
                    >
                      Color
                    </button>
                    <button
                      type="button"
                      aria-pressed={activeMode === "white"}
                      onClick={() => {
                        setMode("white");
                        setPickerOpen(false);
                      }}
                    >
                      White
                    </button>
                  </div>
                )}
              </div>
              {activeMode === "white" ? (
                <div className="control">
                  <LightRange
                    id={`${id}-temperature`}
                    label={`${name} white temperature`}
                    value={state?.temperature}
                    min={whiteRange.min}
                    max={whiteRange.max}
                    valueText={(value) => `${value} Kelvin`}
                    disabled={controlsDisabled}
                    temperature
                    onChange={(temperature) =>
                      onChange(device.id, { temperature })
                    }
                  />
                  <div className="temperature-labels">
                    <span>Warm</span>
                    <output htmlFor={`${id}-temperature`}>
                      {state?.temperature ? `${state.temperature} K` : "—"}
                    </output>
                    <span>Cool</span>
                  </div>
                </div>
              ) : (
                <div
                  onKeyDown={(event) => {
                    if (event.key === "Escape" && pickerOpen) {
                      setPickerOpen(false);
                      pickerButton.current?.focus();
                    }
                  }}
                >
                  <div className="color-row">
                    {colors.map(({ name: colorName, hex: swatch }) => (
                      <button
                        key={swatch}
                        type="button"
                        className="swatch"
                        aria-label={`${colorName} color for ${name}`}
                        aria-pressed={Boolean(state?.rgb) && hex === swatch}
                        style={{ "--swatch": swatch } as CSSProperties}
                        disabled={controlsDisabled}
                        onClick={() =>
                          onChange(device.id, { rgb: fromHex(swatch) }, true)
                        }
                      >
                        <span>
                          {state?.rgb && hex === swatch && (
                            <Check size={15} strokeWidth={2.5} />
                          )}
                        </span>
                      </button>
                    ))}
                    <button
                      ref={pickerButton}
                      type="button"
                      className="picker-toggle"
                      aria-expanded={pickerOpen && !controlsDisabled}
                      aria-controls={`${id}-picker`}
                      disabled={controlsDisabled}
                      onClick={() => setPickerOpen(!pickerOpen)}
                    >
                      <span className="color-wheel" aria-hidden="true" />
                      Custom <ChevronDown size={14} aria-hidden="true" />
                    </button>
                  </div>
                  {pickerOpen && !controlsDisabled && (
                    <div className="picker-panel" id={`${id}-picker`}>
                      <HexColorPicker
                        color={hex}
                        onChange={updateColor}
                        aria-label={`Custom color for ${name}`}
                      />
                      <label className="hex-input">
                        Hex color
                        <HexColorInput
                          prefixed
                          color={hex}
                          onChange={updateColor}
                        />
                      </label>
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </div>
      )}
      {error && (
        <p className="light-error" role="alert">
          {error}
        </p>
      )}
    </article>
  );
});

type RangeProps = {
  id: string;
  label: string;
  value?: number | null;
  min: number;
  max: number;
  valueText?: (value: number) => string;
  disabled: boolean;
  temperature?: boolean;
  onChange(value: number): void;
};

function LightRange({
  id,
  label,
  value,
  min,
  max,
  valueText,
  disabled,
  temperature,
  onChange,
}: RangeProps) {
  const displayed = Math.max(min, Math.min(max, value ?? min));
  const percent = max > min ? ((displayed - min) / (max - min)) * 100 : 100;
  return (
    <input
      id={id}
      type="range"
      className="light-range"
      aria-label={label}
      aria-valuetext={valueText?.(displayed) ?? `${displayed}%`}
      min={min}
      max={max}
      step={temperature ? 25 : 1}
      value={displayed}
      disabled={disabled || min >= max}
      style={{ "--range-progress": `${percent}%` } as CSSProperties}
      data-temperature={temperature || undefined}
      onChange={(event) => onChange(event.currentTarget.valueAsNumber)}
    />
  );
}
