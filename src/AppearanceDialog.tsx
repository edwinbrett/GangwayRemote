import type { ReactNode } from "react";
import { ACCENTS, DEFAULTS, setAppearance, THEMES, useAppearance, type Appearance, type Theme } from "./appearance";
import { Dialog } from "./PromptDialog";

/** One choice out of a few. */
function Choice<K extends keyof Appearance>({ name, title, options }: { name: K; title: string; options: [Appearance[K], ReactNode][] }) {
  const appearance = useAppearance();
  return (
    <fieldset className="segments">
      <legend>{title}</legend>
      {options.map(([value, label]) => (
        <label key={value}>
          <input type="radio" name={name} value={value} checked={appearance[name] === value} onChange={() => setAppearance({ [name]: value })} />
          {label}
        </label>
      ))}
    </fieldset>
  );
}

/** Shows every change right away, in all windows. */
export function AppearanceDialog({ onClose }: { onClose: () => void }) {
  const { accent } = useAppearance();
  return (
    <Dialog title="Appearance" onCancel={onClose} onSubmit={onClose}>
      <Choice name="mode" title="Brightness" options={[["system", "Same as this computer"], ["light", "Light"], ["dark", "Dark"]]} />
      <fieldset className="themes">
        <legend>Theme</legend>
        {(Object.keys(THEMES) as Theme[]).map((theme) => (
          <ThemeCard key={theme} theme={theme} />
        ))}
      </fieldset>
      <fieldset className="accents">
        <legend>Highlight color</legend>
        {Object.entries(ACCENTS).map(([color, name]) => (
          <input key={color} type="radio" name="accent" aria-label={name} title={name} style={{ background: color }} checked={accent === color} onChange={() => setAppearance({ accent: color })} />
        ))}
        <label className="own" data-on={!(accent in ACCENTS)}>
          <input type="color" value={accent} onChange={(e) => setAppearance({ accent: e.target.value })} />
          Your own
        </label>
      </fieldset>
      <Choice name="kinds" title="Connection types" options={[["icons", "Icons"], ["text", "Text"]]} />
      <Choice name="terminal" title="Terminals" options={[["dark", "Always dark"], ["match", "Same as the app"]]} />
      <footer>
        <button type="button" onClick={() => setAppearance(DEFAULTS)}>
          Use the defaults
        </button>
        <button className="primary">Done</button>
      </footer>
    </Dialog>
  );
}

function ThemeCard({ theme }: { theme: Theme }) {
  const appearance = useAppearance();
  return (
    <label className="theme" data-theme={theme}>
      <span className="sample" aria-hidden="true">
        <span />
        <span />
      </span>
      <span className="pick">
        <input type="radio" name="theme" value={theme} checked={appearance.theme === theme} onChange={() => setAppearance({ theme })} />
        {THEMES[theme]}
      </span>
    </label>
  );
}
