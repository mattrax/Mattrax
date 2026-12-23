package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UserErrorsTest {
    @Test
    fun discoveryFailureCombinesGuidanceAndAdminDetail() {
        val copy = UserErrors.describe(
            "discovery_not_found",
            "No DNS record was found for androidenrollment.example.com.",
        )
        assertNotNull(copy)
        assertEquals("We couldn't find your organisation", copy!!.title)
        assertTrue(copy.message.contains("work email address is correct"))
        assertTrue(copy.message.contains("Ask your IT administrator"))
        assertTrue(copy.message.contains("discovery_not_found"))
        assertTrue(copy.message.contains("androidenrollment.example.com"))
        assertFalse(copy.title.contains("_"))
    }

    @Test
    fun httpErrorsExplainTheNextStep() {
        val notFound = UserErrors.describe("http_404")
        assertEquals("We couldn't reach your organisation's Mattrax server", notFound!!.title)
        assertTrue(notFound.message.contains("http_404"))

        val serverError = UserErrors.describe("http_503")
        assertEquals("Your organisation's Mattrax server had a problem", serverError!!.title)
    }

    @Test
    fun enrollmentUrlFailuresSayWhatToAskFor() {
        val gone = UserErrors.describe("enrollment_not_found")
        assertEquals("This enrollment link isn't valid any more", gone!!.title)
        val disabled = UserErrors.describe("android_enrollment_disabled")
        assertTrue(disabled!!.title.contains("Android enrollment"))
    }

    @Test
    fun simpleFixesStayShort() {
        val copy = UserErrors.describe("invalid_email", "invalid email address")
        assertEquals("Check your work email", copy!!.title)
        assertFalse(copy.message.contains("IT administrator"))
        assertFalse(copy.message.contains("invalid_email"))
    }

    @Test
    fun unknownErrorsKeepTheCodeForDebugging() {
        val copy = UserErrors.describe("brand_new_error", "something technical")
        assertEquals("Something went wrong", copy!!.title)
        assertTrue(copy.message.contains("brand_new_error"))
        assertTrue(copy.message.contains("something technical"))
    }
}
