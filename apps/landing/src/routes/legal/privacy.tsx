import { LegalLink, LegalList, LegalPage, LegalSection } from "~/components/legal-page";

const LAST_UPDATED = "12th May 2026";

export default function PrivacyPage() {
  return (
    <LegalPage
      path="/legal/privacy"
      metaTitle="Privacy Policy — Mattrax"
      title="Privacy Policy"
      description="How Mattrax collects, uses, stores and protects your information, which third-party services we rely on, and the rights you have over your data."
      lastUpdated={LAST_UPDATED}
      backHref="/legal"
      backLabel="Back to legal"
    >
      <LegalSection title="Overview">
        <p>
          This Privacy Policy explains how we collect, use, and protect information when you use
          our service.
        </p>
      </LegalSection>

      <LegalSection title="Information We Collect">
        <LegalList>
          <li>Account and billing information</li>
          <li>Information you provide directly to us</li>
          <li>
            Technical information such as IP address, browser type, device information, and usage
            data
          </li>
          <li>API data necessary to provide the service</li>
        </LegalList>
      </LegalSection>

      <LegalSection title="How We Use Information">
        <LegalList>
          <li>Provide and maintain the service</li>
          <li>Process payments and manage subscriptions</li>
          <li>Improve reliability, security, and performance</li>
          <li>Respond to support requests</li>
          <li>Prevent abuse and unauthorized access</li>
        </LegalList>
      </LegalSection>

      <LegalSection title="Data Storage">
        <p>
          We store data only for as long as necessary to operate the service and meet legal
          obligations.
        </p>
      </LegalSection>

      <LegalSection title="Third-Party Services">
        <p>
          We may use third-party providers for services such as payment processing, analytics,
          hosting and infrastructure, and error monitoring.
        </p>
        <p>These providers may process data on our behalf.</p>
      </LegalSection>

      <LegalSection title="Security">
        <p>
          We take reasonable measures to protect your information, but no method of transmission or
          storage is completely secure. See our <LegalLink href="/legal/security">Security Policy</LegalLink>{" "}
          for how to report a vulnerability.
        </p>
      </LegalSection>

      <LegalSection title="Your Rights">
        <p>
          Depending on your location, you may have rights to access your data, request correction or
          deletion, object to certain processing, and request data export.
        </p>
        <p>To make a request, contact us using the information below.</p>
      </LegalSection>

      <LegalSection title="Children's Privacy">
        <p>The service is not intended for children under 13.</p>
      </LegalSection>

      <LegalSection title="Changes to This Policy">
        <p>
          We may update this Privacy Policy from time to time. Continued use of the service after
          changes become effective constitutes acceptance of the updated policy.
        </p>
      </LegalSection>

      <LegalSection title="Contact">
        <p>
          If you have questions about this Privacy Policy, contact us at{" "}
          <LegalLink href="mailto:hello@mattrax.app">hello@mattrax.app</LegalLink>.
        </p>
      </LegalSection>
    </LegalPage>
  );
}
