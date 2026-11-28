import { useState, type ReactNode } from "react";
import { APP_NAME } from "../../brand";
import { StatusBar } from "../../app/StatusBar";
import type { ModelCard } from "../../ipc/bindings";
import { Calibrate } from "./steps/Calibrate";
import { Download } from "./steps/Download";
import { Hardware } from "./steps/Hardware";
import { Updates } from "./steps/Updates";
import { Welcome } from "./steps/Welcome";
import "../../app/shell.css";
import "./firstRun.css";

export type Step = "welcome" | "hardware" | "download" | "updates" | "calibrate";

const STEPS: { id: Step; label: string }[] = [
  { id: "welcome", label: "Welcome" },
  { id: "hardware", label: "This PC" },
  { id: "download", label: "Download" },
  { id: "updates", label: "Updates" },
  { id: "calibrate", label: "Speed check" },
];

/** The frame every setup screen sits in: wordmark, optional steps, status. */
export function SetupFrame({
  steps,
  online = false,
  children,
}: {
  steps?: ReactNode;
  online?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="setup">
      <header className="setup__bar">
        <div className="setup__wordmark">{APP_NAME}</div>
        {steps}
        <StatusBar state={online ? "network" : "idle"} />
      </header>
      <main className="setup__main">
        <div className="setup__page">{children}</div>
      </main>
    </div>
  );
}

interface FirstRunProps {
  /** Setup is finished (or the speed check skipped): show the notebook. */
  onDone: () => void;
  /** Start somewhere other than the welcome screen (tests, resuming). */
  initialStep?: Step;
}

/**
 * First run, in order: welcome, hardware check and model pick, download,
 * the updates question, and a short speed check. Then a new page.
 */
export function FirstRun({ onDone, initialStep = "welcome" }: FirstRunProps) {
  const [step, setStep] = useState<Step>(initialStep);
  const [model, setModel] = useState<ModelCard | null>(null);
  const [online, setOnline] = useState(false);
  const current = STEPS.findIndex((s) => s.id === step);

  const steps = (
    <ol className="setup__steps" aria-label="Setup">
      {STEPS.map((s, i) => (
        <li
          key={s.id}
          aria-current={i === current ? "step" : undefined}
          data-state={i < current ? "done" : i === current ? "current" : "later"}
        >
          {s.label}
        </li>
      ))}
    </ol>
  );

  let body: ReactNode;
  switch (step) {
    case "welcome":
      body = (
        <Welcome
          onNext={() => {
            setStep("hardware");
          }}
        />
      );
      break;
    case "hardware":
      body = (
        <Hardware
          onPick={(m) => {
            setModel(m);
            setStep("download");
          }}
        />
      );
      break;
    case "download":
      body = model ? (
        <Download
          model={model}
          onOnline={setOnline}
          onDone={() => {
            setOnline(false);
            setStep("updates");
          }}
          onBack={() => {
            setOnline(false);
            setStep("hardware");
          }}
        />
      ) : null;
      break;
    case "updates":
      body = (
        <Updates
          onNext={() => {
            setStep("calibrate");
          }}
        />
      );
      break;
    case "calibrate":
      body = <Calibrate onDone={onDone} />;
      break;
  }

  return (
    <SetupFrame steps={steps} online={online}>
      {body}
    </SetupFrame>
  );
}
