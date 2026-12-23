import { localSignIn } from "@/app/actions/auth";
import EntraLogin from "./EntraLogin";

export const dynamic = "force-dynamic";

export default async function LoginPage({searchParams}: {searchParams: Promise<{denied?:string;next?:string}>}) {
  if (process.env.S10_AUTH_MODE !== "local") return <EntraLogin />;
  return <main style={{maxWidth:480,margin:"12vh auto",padding:24}}>
    <h1>S10 local console</h1>
    <form action={localSignIn} className="panel">
      <input type="hidden" name="next" value={(await searchParams).next??"/"}/>
      <label>Operator token
        <input style={{display:"block",width:"100%",margin:"12px 0"}} type="password"
          name="token" required maxLength={64} autoComplete="current-password" />
      </label>
      {(await searchParams).denied && <p role="alert">Sign-in failed.</p>}
      <button type="submit">Sign in</button>
    </form>
  </main>;
}
