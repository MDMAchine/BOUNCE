// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package com.mdmachine.bounce

import com.mdmachine.bounce.queue.JobResult
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BounceNativeTest {
    @Test fun parseConvertReplyHandlesOkStoppedAndErrors() {
        assertEquals(JobResult.Done, BounceNative.parseConvertReply("ok"))
        assertEquals(JobResult.Stopped, BounceNative.parseConvertReply("stopped"))
        val err = BounceNative.parseConvertReply("err:unknown preset 'bad'")
        assertTrue(err is JobResult.Failed)
        assertEquals("unknown preset 'bad'", (err as JobResult.Failed).message)
        val unexpected = BounceNative.parseConvertReply("weird")
        assertTrue(unexpected is JobResult.Failed)
        assertTrue((unexpected as JobResult.Failed).message.contains("weird"))
    }
}
