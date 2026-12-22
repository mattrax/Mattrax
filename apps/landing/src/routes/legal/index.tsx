import { LegalDocumentLink, LegalPage } from "~/components/legal-page";

const DESCRIPTION = "The legal documents for the Mattrax website, Mattrax Cloud and Mattrax Services: our privacy policy, terms of service and security policy.";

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
        description="How Mattrax collects, uses, stores and protects your information, which third-party services we rely on, and the rights you have over your data."
        lastUpdated="12th May 2026"
      />
      <LegalDocumentLink
        href="/legal/terms"
        title="Terms of Service"
        description="The terms governing access to and use of Mattrax: accounts and billing, acceptable use, intellectual property, liability, termination and governing law."
        lastUpdated="12th May 2026"
      />
      <LegalDocumentLink
        href="/legal/security"
        title="Security Policy"
        description="How to report a security vulnerability in Mattrax, what to expect after you do, what is in scope, our safe harbor and how we handle coordinated disclosure."
        lastUpdated="20th December 2026"
      />
    </LegalPage>
  );
}
