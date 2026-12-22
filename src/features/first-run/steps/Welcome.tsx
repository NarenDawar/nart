import { APP_NAME } from "../../../brand";
import { Icon } from "../../../icons";

export function Welcome({ onNext }: { onNext: () => void }) {
  return (
    <section className="setup-step" aria-labelledby="welcome-title">
      <h1 id="welcome-title" className="setup-step__title" tabIndex={-1}>
        Welcome to {APP_NAME}
      </h1>
      <p className="setup-step__lead">
        {APP_NAME} is a notebook where you write with an AI model that runs on this computer.
        Everything you write stays on this computer unless you choose otherwise.
      </p>
      <p className="setup-step__body">
        Setting up takes a few minutes. {APP_NAME} looks at what this PC can run, downloads one
        model, and times a short reply. Then you can start writing.
      </p>
      <div className="setup-step__actions">
        <button type="button" className="primary-button" onClick={onNext}>
          Get started
        </button>
      </div>
      <p className="setup-step__note">
        <Icon.Lock size={14} />
        <span>The model download is the only time setup uses the internet.</span>
      </p>
    </section>
  );
}
