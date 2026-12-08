import { type FormEvent, useState } from "react";
import { useLogin } from "react-admin";

export function LoginPage() {
  const login = useLogin();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setPending(true);
    setError(null);
    try {
      await login({ username, password });
    } catch (err) {
      setError(err instanceof Error ? err.message : "Login failed.");
    } finally {
      setPending(false);
    }
  };

  return (
    <main className="wp-login">
      <h1>wp-rust</h1>
      <form className="login-form" onSubmit={submit}>
        {error ? <p className="login-error">{error}</p> : null}
        <label>
          Username or Email Address
          <input
            name="username"
            autoComplete="username"
            value={username}
            onChange={(event) => setUsername(event.target.value)}
            required
          />
        </label>
        <label>
          Password
          <input
            name="password"
            type="password"
            autoComplete="current-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            required
          />
        </label>
        <button type="submit" disabled={pending}>
          {pending ? "Logging in…" : "Log In"}
        </button>
        <p className="login-note">You stay logged in until you close this tab.</p>
      </form>
    </main>
  );
}
