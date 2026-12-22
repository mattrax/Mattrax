import { LegalLink, LegalList, LegalPage, LegalSection } from "~/components/legal-page";

const LAST_UPDATED = "12th May 2026";

export default function TermsPage() {
  return (
    <LegalPage
      path="/legal/terms"
      metaTitle="Terms of Service — Mattrax"
      title="Terms of Service"
      description="The terms governing access to and use of Mattrax: accounts and billing, acceptable use, intellectual property, liability, termination and governing law."
      lastUpdated={LAST_UPDATED}
      backHref="/legal"
      backLabel="Back to legal"
    >
      <LegalSection title="Overview">
        <p>
          These Terms of Service govern your access to and use of our service. By using the
          service, you agree to these Terms.
        </p>
      </LegalSection>

      <LegalSection title="Use of the Service">
        <LegalList>
          <li>You may use the service only in compliance with applicable laws and these Terms.</li>
          <li>You must not misuse or interfere with the service.</li>
          <li>You must not attempt unauthorized access to systems or data.</li>
          <li>
            You are responsible for activity conducted through your account or API credentials.
          </li>
        </LegalList>
      </LegalSection>

      <LegalSection title="Accounts and Billing">
        <p>
          Paid features may require a subscription or one-time payment. Billing is handled through
          third-party payment providers.
        </p>
      </LegalSection>

      <LegalSection title="Acceptable Use">
        <LegalList>
          <li>You agree not to use the service to violate laws or regulations.</li>
          <li>You agree not to transmit malware or malicious code.</li>
          <li>You agree not to abuse, disrupt, or overload the service.</li>
          <li>You agree not to infringe intellectual property rights.</li>
          <li>You agree not to access data or systems without authorization.</li>
        </LegalList>
      </LegalSection>

      <LegalSection title="Intellectual Property">
        <p>
          The service, including software, branding, and content, is owned by us or our licensors
          and is protected by applicable intellectual property laws.
        </p>
      </LegalSection>

      <LegalSection title="Third-Party Services">
        <p>
          The service may integrate with or rely on third-party services. We are not responsible for
          third-party products, services, or content.
        </p>
      </LegalSection>

      <LegalSection title="Disclaimer">
        <p>
          The service is provided as is and as available without warranties of any kind, whether
          express or implied.
        </p>
      </LegalSection>

      <LegalSection title="Limitation of Liability">
        <p>
          To the maximum extent permitted by law, we are not liable for any indirect, incidental,
          special, consequential, or punitive damages, including loss of data, profits, or business
          opportunities.
        </p>
      </LegalSection>

      <LegalSection title="Termination">
        <p>
          We may suspend or terminate access to the service at any time, including for violations
          of these Terms.
        </p>
      </LegalSection>

      <LegalSection title="Changes to These Terms">
        <p>
          We may update these Terms from time to time. Continued use of the service after changes
          become effective constitutes acceptance of the updated Terms.
        </p>
      </LegalSection>

      <LegalSection title="Governing Law">
        <p>
          These Terms are governed by the laws applicable in your jurisdiction, without regard to
          conflict of law principles.
        </p>
      </LegalSection>

      <LegalSection title="Contact">
        <p>
          If you have questions about these Terms, contact us at{" "}
          <LegalLink href="mailto:hello@mattrax.app">hello@mattrax.app</LegalLink>.
        </p>
      </LegalSection>
    </LegalPage>
  );
}
