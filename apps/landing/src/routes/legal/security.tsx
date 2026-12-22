import { LegalLink, LegalList, LegalPage, LegalSection } from "~/components/legal-page";

const LAST_UPDATED = "20th December 2026";

export default function SecurityPage() {
  return (
    <LegalPage
      path="/legal/security"
      metaTitle="Security Policy — Mattrax"
      title="Security Policy"
      eyebrow="Trust"
      description="How to report a security vulnerability in Mattrax, what to expect after you do, what is in scope, our safe harbor and how we handle coordinated disclosure."
      lastUpdated={LAST_UPDATED}
      backHref="/legal"
      backLabel="Back to legal"
    >
      <LegalSection title="Reporting a Vulnerability">
        <p>
          If you believe you have found a security vulnerability in Mattrax, email{" "}
          <LegalLink href="mailto:security@mattrax.app">security@mattrax.app</LegalLink>. Include a
          description of the issue, the steps needed to reproduce it, and the impact you believe it
          has. Please do not open a public issue for security reports.
        </p>
        <p>
          You can also reach us at{" "}
          <LegalLink href="mailto:hello@mattrax.app">hello@mattrax.app</LegalLink> if you are unsure
          whether a finding is security-sensitive.
        </p>
      </LegalSection>

      <LegalSection title="What to Expect">
        <LegalList>
          <li>We will acknowledge your report as soon as practical.</li>
          <li>We will investigate and keep you updated on our progress.</li>
          <li>
            We will credit you for a valid report if you would like, and coordinate disclosure
            timing with you.
          </li>
        </LegalList>
      </LegalSection>

      <LegalSection title="Scope">
        <p>This policy covers Mattrax software and services, including this website.</p>
        <LegalList>
          <li>Mattrax open-source repositories and released binaries.</li>
          <li>The hosted Mattrax service and its APIs.</li>
          <li>mattrax.app and its public assets.</li>
        </LegalList>
        <p>
          Reports about third-party services, social engineering, physical attacks, spam, or denial
          of service are out of scope. Only test accounts and data you own or have permission to
          use.
        </p>
      </LegalSection>

      <LegalSection title="Safe Harbor">
        <p>
          We welcome good-faith security research. If you follow this policy, we will not pursue
          legal action against you for discovering or reporting a vulnerability. During your
          research, do not access or modify data you do not own, do not disrupt the service, and
          give us reasonable time to fix an issue before publicly disclosing it.
        </p>
      </LegalSection>

      <LegalSection title="Security Practices">
        <LegalList>
          <li>Account access uses passkeys and optional authenticator-app two-factor authentication.</li>
          <li>Sensitive actions require a recent step-up confirmation.</li>
          <li>API tokens are short-lived, scoped to a client, and stored only as hashes.</li>
          <li>Secrets are kept encrypted and out of configuration repositories.</li>
          <li>Every deployment is built from reviewed configuration and tracked in Git.</li>
        </LegalList>
      </LegalSection>

      <LegalSection title="Legal">
        <p>
          For information about how we handle personal data, see our{" "}
          <LegalLink href="/legal/privacy">Privacy Policy</LegalLink>. For the terms governing use of the
          service, see our <LegalLink href="/legal/terms">Terms of Service</LegalLink>.
        </p>
      </LegalSection>
    </LegalPage>
  );
}
