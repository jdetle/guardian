import { LoginFrame } from "./LoginFrame";
import { localSignIn } from "@/app/actions/auth";
import EntraLogin from "./EntraLogin";

export const dynamic = "force-dynamic";

export default async function LoginPage({searchParams}: {searchParams: Promise<{denied?:string;next?:string}>}) {
  if (process.env.S10_AUTH_MODE !== "local") return <EntraLogin />;
  const { next, denied } = await searchParams;
  return (
    <LoginFrame>
      <form action={localSignIn} className="panel">
        <input type="hidden" name="next" value={next ?? "/"} />
        <label>
          Operator token
          <input type="password" name="token" required maxLength={64} autoComplete="current-password" />
        </label>
        {denied ? <p role="alert" className="bad">That token did not work. Check it and try again.</p> : null}
        <button type="submit">Sign in</button>
      </form>
    </LoginFrame>
  );
}
