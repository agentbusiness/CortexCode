/**
 * The controls every native interface is drawn with: the theme's switch (`.sw`), segments
 * (`.seg-set`), field (`.field`), writing box (`.write`), list rows (`.lst`) and detents. A described
 * interface never brings a control of its own; it names one of these.
 */

import type { ReactNode } from 'react';

export interface Option {
  value: string;
  label: string;
}

/** A labelled row: the label at the left, the control at the right, a hairline above. */
export function Row({ label, hint, problem, children }: { label: string; hint?: string; problem?: string; children: ReactNode }) {
  return (
    <div className="cx-aui-row">
      <div className="cx-aui-row-main">
        <span className="cx-aui-label">{label}</span>
        <span className="grow" />
        {children}
      </div>
      {hint && <p className="cx-aui-hint">{hint}</p>}
      {problem && <p className="cx-aui-problem" role="alert">{problem}</p>}
    </div>
  );
}

/** A labelled block: the label above a control that takes the whole width. */
export function Block({ label, hint, problem, children }: { label: string; hint?: string; problem?: string; children: ReactNode }) {
  return (
    <div className="cx-aui-block">
      {label && <span className="cx-aui-label">{label}</span>}
      {children}
      {hint && <p className="cx-aui-hint">{hint}</p>}
      {problem && <p className="cx-aui-problem" role="alert">{problem}</p>}
    </div>
  );
}

export function Toggle({ on, label, disabled, onChange }: { on: boolean; label: string; disabled?: boolean; onChange: (on: boolean) => void }) {
  return <button type="button" className="sw" aria-pressed={on} aria-label={label} disabled={disabled} onClick={() => onChange(!on)} />;
}

/** One of a few: segments. */
export function Segments({ options, value, label, disabled, onChange }: { options: Option[]; value: string; label: string; disabled?: boolean; onChange: (value: string) => void }) {
  return (
    <div className="seg-set cx-aui-seg" role="group" aria-label={label}>
      {options.map((option) => (
        <button key={option.value} type="button" aria-pressed={option.value === value} disabled={disabled} onClick={() => onChange(option.value)}>{option.label}</button>
      ))}
    </div>
  );
}

/** Whether a set of options reads as segments: few, and short. */
export function fitsSegments(options: Option[]): boolean {
  return options.length > 0 && options.length <= 5 && options.every((option) => option.label.length <= 18);
}

/** One of many: a row per option, the chosen one marked. */
export function ChoiceRows({ options, value, label, disabled, onChange }: { options: Option[]; value: string; label: string; disabled?: boolean; onChange: (value: string) => void }) {
  return (
    <ul className="lst cx-aui-choices" aria-label={label}>
      {options.map((option) => (
        <li key={option.value} className={option.value === value ? 'sel' : undefined}>
          <button type="button" aria-pressed={option.value === value} disabled={disabled} onClick={() => onChange(option.value)}>
            <span className="cx-aui-choice">{option.label}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

/** Any number of many: a row per option with its own switch. */
export function MultiRows({ options, values, label, disabled, onChange }: { options: Option[]; values: string[]; label: string; disabled?: boolean; onChange: (values: string[]) => void }) {
  const flip = (value: string, on: boolean) => onChange(on ? [...values.filter((v) => v !== value), value] : values.filter((v) => v !== value));
  return (
    <div className="cx-aui-multi" role="group" aria-label={label}>
      {options.map((option) => (
        <div key={option.value} className="cx-aui-row">
          <div className="cx-aui-row-main">
            <span className="cx-aui-label">{option.label}</span>
            <span className="grow" />
            <Toggle on={values.includes(option.value)} label={option.label} disabled={disabled} onChange={(on) => flip(option.value, on)} />
          </div>
        </div>
      ))}
    </div>
  );
}

export type InputKind = 'text' | 'long' | 'number' | 'hidden' | 'email' | 'url' | 'date' | 'time' | 'datetime';

const INPUT_TYPE: Record<Exclude<InputKind, 'long'>, string> = {
  text: 'text',
  number: 'text',
  hidden: 'password',
  email: 'email',
  url: 'url',
  date: 'date',
  time: 'time',
  datetime: 'datetime-local',
};

/** A line of text (`.field`), a longer text (`.write`), a date or a time. */
export function TextInput({ kind, value, label, placeholder, min, max, disabled, onChange }: {
  kind: InputKind;
  value: string;
  label: string;
  placeholder?: string;
  min?: string;
  max?: string;
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  if (kind === 'long') {
    return <textarea className="write cx-aui-write" aria-label={label} placeholder={placeholder} value={value} disabled={disabled} rows={3} onChange={(event) => onChange(event.target.value)} />;
  }
  return (
    <span className="field cx-aui-field">
      <input
        type={INPUT_TYPE[kind]}
        inputMode={kind === 'number' ? 'decimal' : undefined}
        autoComplete="off"
        spellCheck={kind === 'text'}
        aria-label={label}
        placeholder={placeholder}
        value={value}
        min={min}
        max={max}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value)}
      />
    </span>
  );
}

/**
 * A number between two ends, chosen as a step: each stop is a segment, never a typed number. With
 * more stops than fit, five evenly spaced ones stand for the range.
 */
export function Steps({ min, max, count, value, label, disabled, onChange }: { min: number; max: number; count: number | null; value: number; label: string; disabled?: boolean; onChange: (value: number) => void }) {
  const stops = stepStops(min, max, count);
  const nearest = stops.reduce((best, stop) => (Math.abs(stop - value) < Math.abs(best - value) ? stop : best), stops[0] ?? min);
  return (
    <Segments
      label={label}
      disabled={disabled}
      value={String(nearest)}
      options={stops.map((stop) => ({ value: String(stop), label: String(stop) }))}
      onChange={(next) => onChange(Number(next))}
    />
  );
}

export function stepStops(min: number, max: number, count: number | null): number[] {
  if (!(max > min)) return [min];
  const whole = Number.isInteger(min) && Number.isInteger(max);
  const natural = count && count >= 1 ? count : whole ? max - min : 4;
  const parts = natural <= 6 ? natural : 4;
  const stops: number[] = [];
  for (let i = 0; i <= parts; i++) {
    const raw = min + ((max - min) * i) / parts;
    const stop = whole && natural > 6 ? Math.round(raw) : Number(raw.toFixed(4));
    if (!stops.includes(stop)) stops.push(stop);
  }
  return stops;
}
