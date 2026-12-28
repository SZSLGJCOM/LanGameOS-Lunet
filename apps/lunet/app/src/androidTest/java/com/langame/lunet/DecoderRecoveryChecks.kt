package com.langame.lunet

internal fun verifyDecoderRecoveryBudget() {
    verifyVideoDecodeLiveness()
    verifyDecoderRecoveryPolicy()
    val budget = DecoderRecoveryBudget()
    check(budget.begin(1))
    check(!budget.expired(8_000_000_000))
    check(budget.expired(8_000_000_001))
    budget.presented()
    check(!budget.expired(9_000_000_000))
    check(budget.begin(10_000_000_000)); budget.presented()
    check(budget.begin(20_000_000_000)); budget.presented()
    check(!budget.begin(30_000_000_000)) { "Successful frames erased the rolling recovery limit" }
    check(budget.begin(60_000_000_001))
    check(budget.count == 3)
}
