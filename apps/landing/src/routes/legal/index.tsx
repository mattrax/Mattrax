import { LegalDocumentLink, LegalPage } from "~/components/legal-page";

const DESCRIPTION = "The legal documents for the Mattrax website and hosted services.";

export default function LegalPageIndex() {
  return (
    <LegalPage
      path="/legal"
      metaTitle="Legal — Mattrax"
      title="Legal"
      eyebrow="Policies"
      description={DESCRIPTION}
      intro={DESCRIPTION}
    >
      <LegalDocumentLink
        href="/legal/privacy"
        title="Privacy Policy"
        description="How Mattrax collects, uses and protects information when you use our service."
        lastUpdated="12th May 2026"
      />
      <LegalDocumentLink
        href="/legal/terms"
        title="Terms of Service"
        description="The terms governing access to and use of the Mattrax service."
        lastUpdated="12th May 2026"
      />
      <LegalDocumentLink
        href="/legal/security"
        title="Security Policy"
        description="How to report a security vulnerability in Mattrax and how we handle coordinated disclosure."
        lastUpdated="20th December 2026"
      />
    </LegalPage>
  );
}
