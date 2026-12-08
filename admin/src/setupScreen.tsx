import { type ReactNode, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { WpHttpError } from "./api";
import {
  type SetupErrors,
  type SetupStep,
  type SetupValues,
  LOGIN_PATH,
  emptySetupValues,
  errorsFromApi,
  hasSetupErrors,
  passwordStrength,
  randomPassword,
  stepAfterFailure,
  submitSetup,
  validateSetup,
  valuesAfterInstall,
  defaultSiteUrl,
} from "./setup";

type SetupScreenProps = {
  step: SetupStep;
  values: SetupValues;
  errors: SetupErrors;
  suggestion: string;
  needsToken: boolean;
  pending?: boolean;
  onChange?: (patch: Partial<SetupValues>) => void;
  onContinue?: () => void;
  onSubmit?: () => void;
  onUseSuggestion?: () => void;
};

export function SetupScreen({
  step,
  values,
  errors,
  suggestion,
  needsToken,
  pending = false,
  onChange,
  onContinue,
  onSubmit,
  onUseSuggestion,
}: SetupScreenProps) {
  if (step === "success") {
    return (
      <main className="wp-login">
        <h1>wp-rust</h1>
        <section className="login-form setup-form">
          <p className="setup-steps">Step 3 of 3</p>
          <h2>Success</h2>
          <p>The site is installed. Log in with the administrator username and password you chose.</p>
          <a className="setup-login" href={LOGIN_PATH}>
            Log in
          </a>
        </section>
      </main>
    );
  }

  if (step === "welcome") {
    return (
      <main className="wp-login">
        <h1>wp-rust</h1>
        <form
          className="login-form setup-form"
          onSubmit={(event) => {
            event.preventDefault();
            onContinue?.();
          }}
        >
          <p className="setup-steps">Step 1 of 3</p>
          <h2>Welcome</h2>
          <p>
            This database does not have a site yet. When wp-server starts against a database that is
            not installed, it writes one log line that contains <code>Setup token:</code>. Copy the
            token from that line. This page keeps the token and the administrator password in memory
            until you leave or the install finishes.
          </p>
          {needsToken ? null : (
            <p>
              This server did not report a setup token. Check that it is connected to the database
              you want to install, then read the log again.
            </p>
          )}
          <FormBanner errors={errors} />
          <Field id="token" label="Setup token" error={errors.token}>
            <input
              id="token"
              name="token"
              value={values.token}
              autoComplete="off"
              aria-invalid={errors.token ? true : undefined}
              aria-describedby={errors.token ? "token-error" : undefined}
              onChange={(event) => onChange?.({ token: event.target.value })}
            />
          </Field>
          <button type="submit" disabled={pending}>
            Continue
          </button>
        </form>
      </main>
    );
  }

  const strength = passwordStrength(values.adminPassword);
  const passwordDescribedBy = [
    "admin_password-strength",
    errors.admin_password ? "admin_password-error" : "",
  ]
    .filter((id) => id !== "")
    .join(" ");

  return (
    <main className="wp-login">
      <h1>wp-rust</h1>
      <form
        className="login-form setup-form"
        autoComplete="off"
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit?.();
        }}
      >
        <p className="setup-steps">Step 2 of 3</p>
        <h2>Information needed</h2>
        <FormBanner errors={errors} />
        <Field id="title" label="Site title" error={errors.title}>
          <input
            id="title"
            name="title"
            value={values.title}
            aria-invalid={errors.title ? true : undefined}
            aria-describedby={errors.title ? "title-error" : undefined}
            onChange={(event) => onChange?.({ title: event.target.value })}
          />
        </Field>
        <Field id="url" label="Site URL" error={errors.url}>
          <input
            id="url"
            name="url"
            type="url"
            value={values.url}
            aria-invalid={errors.url ? true : undefined}
            aria-describedby={errors.url ? "url-error" : undefined}
            onChange={(event) => onChange?.({ url: event.target.value })}
          />
        </Field>
        <Field id="admin_user" label="Admin username" error={errors.admin_user}>
          <input
            id="admin_user"
            name="admin_user"
            autoComplete="off"
            value={values.adminUser}
            aria-invalid={errors.admin_user ? true : undefined}
            aria-describedby={errors.admin_user ? "admin_user-error" : undefined}
            onChange={(event) => onChange?.({ adminUser: event.target.value })}
          />
        </Field>
        <div className="setup-field" data-field="admin_password">
          <label htmlFor="admin_password">Password</label>
          <input
            id="admin_password"
            name="admin_password"
            type="password"
            autoComplete="off"
            value={values.adminPassword}
            aria-invalid={errors.admin_password ? true : undefined}
            aria-describedby={passwordDescribedBy}
            onChange={(event) => onChange?.({ adminPassword: event.target.value })}
          />
          {errors.admin_password ? (
            <p className="field-error" id="admin_password-error">
              {errors.admin_password}
            </p>
          ) : null}
          <p
            id="admin_password-strength"
            className="password-strength"
            data-strength={strength.label.toLowerCase()}
          >
            {strength.label}. {strength.hint}
          </p>
          <p className="password-suggestion">
            Suggested password: <code>{suggestion}</code>
          </p>
          <button type="button" className="suggestion-button" onClick={() => onUseSuggestion?.()}>
            Use suggested password
          </button>
        </div>
        <Field id="admin_email" label="Email" error={errors.admin_email}>
          <input
            id="admin_email"
            name="admin_email"
            type="email"
            autoComplete="off"
            value={values.adminEmail}
            aria-invalid={errors.admin_email ? true : undefined}
            aria-describedby={errors.admin_email ? "admin_email-error" : undefined}
            onChange={(event) => onChange?.({ adminEmail: event.target.value })}
          />
        </Field>
        <div className="setup-field" data-field="public">
          <label className="setup-check" htmlFor="public">
            <input
              id="public"
              name="public"
              type="checkbox"
              checked={values.discourageSearch}
              aria-invalid={errors.public ? true : undefined}
              onChange={(event) => onChange?.({ discourageSearch: event.target.checked })}
            />
            Discourage search engines from indexing this site
          </label>
          {errors.public ? (
            <p className="field-error" id="public-error">
              {errors.public}
            </p>
          ) : null}
        </div>
        <div className="setup-field" data-field="sample_content">
          <label className="setup-check" htmlFor="sample_content">
            <input
              id="sample_content"
              name="sample_content"
              type="checkbox"
              checked={values.sampleContent}
              aria-invalid={errors.sample_content ? true : undefined}
              onChange={(event) => onChange?.({ sampleContent: event.target.checked })}
            />
            Add sample content
          </label>
          {errors.sample_content ? (
            <p className="field-error" id="sample_content-error">
              {errors.sample_content}
            </p>
          ) : null}
        </div>
        <button type="submit" disabled={pending}>
          {pending ? "Installing…" : "Install"}
        </button>
      </form>
    </main>
  );
}

export function SetupWizard({ apiBase, needsToken }: { apiBase: string; needsToken: boolean }) {
  const [step, setStep] = useState<SetupStep>("welcome");
  const [values, setValues] = useState<SetupValues>(() => ({
    ...emptySetupValues(),
    url: defaultSiteUrl(),
  }));
  const [errors, setErrors] = useState<SetupErrors>({});
  const [pending, setPending] = useState(false);
  const [suggestion, setSuggestion] = useState(() => randomPassword());
  const submitting = useRef(false);

  const onChange = (patch: Partial<SetupValues>) => {
    setValues((current) => ({ ...current, ...patch }));
  };

  const onContinue = () => {
    const tokenError = validateSetup(values).token;
    if (tokenError) {
      setErrors((current) => ({ ...current, token: tokenError }));
      return;
    }
    setErrors((current) => {
      if (!current.token) {
        return current;
      }
      const next = { ...current };
      delete next.token;
      return next;
    });
    setStep("form");
  };

  const onSubmit = () => {
    if (submitting.current) {
      return;
    }
    const found = validateSetup(values);
    if (hasSetupErrors(found)) {
      setErrors(found);
      setStep(stepAfterFailure(found));
      return;
    }
    submitting.current = true;
    setPending(true);
    setErrors({});
    void submitSetup(apiBase, values)
      .then(() => {
        setValues((current) => valuesAfterInstall(current));
        setSuggestion("");
        setStep("success");
      })
      .catch((error: unknown) => {
        const next =
          error instanceof WpHttpError ? errorsFromApi(error) : { form: "Setup failed." };
        setErrors(next);
        setStep(stepAfterFailure(next));
      })
      .finally(() => {
        submitting.current = false;
        setPending(false);
      });
  };

  return (
    <SetupScreen
      step={step}
      values={values}
      errors={errors}
      suggestion={suggestion}
      needsToken={needsToken}
      pending={pending}
      onChange={onChange}
      onContinue={onContinue}
      onSubmit={onSubmit}
      onUseSuggestion={() => onChange({ adminPassword: suggestion })}
    />
  );
}

/** Installed sites skip the wizard and open the login screen. */
export function InstalledSetupRedirect() {
  const navigate = useNavigate();
  useEffect(() => {
    navigate("/login", { replace: true });
  }, [navigate]);
  return (
    <main className="wp-login">
      <p>This site is already installed. Continue to log in.</p>
    </main>
  );
}

function FormBanner({ errors }: { errors: SetupErrors }) {
  if (!errors.form) {
    return null;
  }
  return (
    <p className="login-error" role="alert">
      {errors.form}
      {errors.code === "wp_rust_already_installed" ? (
        <>
          {" "}
          <a href={LOGIN_PATH}>Log in</a>
        </>
      ) : null}
    </p>
  );
}

function Field({
  id,
  label,
  error,
  children,
}: {
  id: string;
  label: string;
  error?: string;
  children: ReactNode;
}) {
  return (
    <div className="setup-field" data-field={id}>
      <label htmlFor={id}>{label}</label>
      {children}
      {error ? (
        <p className="field-error" id={`${id}-error`}>
          {error}
        </p>
      ) : null}
    </div>
  );
}
