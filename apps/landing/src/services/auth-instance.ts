import { Context } from "effect";
import type { Auth } from "./auth";

export class AuthInstance extends Context.Service<AuthInstance, Auth>()("mattrax/services/AuthInstance") {}
