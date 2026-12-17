package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UserErrorsTest {
    @Test
    fun discoveryFailureIsPlainLanguageAndKeepsAdminDetail() {
        val copy = UserErrors.describe(
            "discovery_not_found",
            "No DNS record was found for androidenrollment.example.com.",
        )
        assertNotNull(copy)
        assertEquals("We couldn't find your organisation", copy!!.title)
        assertTrue(copy.message.contains("IT administrator"))
        assertTrue(copy.supportText.contains("discovery_not_found"))
        assertTrue(copy.supportText.contains("androidenrollment.example.com"))
        assertFalse(copy.title.contains("_"))
    }

    @Test
    fun httpErrorsExplainTheNextStep() {
        val notFound = UserErrors.describe("http_404")
        assertEquals("We couldn't reach your organisation's Mattrax server", notFound!!.title)
        assertTrue(notFound.message.contains("IT administrator"))

        val serverError = UserErrors.describe("http_503")
        assertEquals("Your organisation's Mattrax server had a problem", serverError!!.title)
    }

    @Test
    fun unknownErrorsKeepTheCodeForDebugging() {
        val copy = UserErrors.describe("brand_new_error", "something technical")
        assertEquals("Something went wrong", copy!!.title)
        assertTrue(copy.supportText.contains("brand_new_error"))
        assertTrue(copy.supportText.contains("something technical"))
    }
}
