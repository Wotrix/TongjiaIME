// Keep standard assert() active for the custom test runner in every build mode.
#ifndef NIAN_TESTS_UNIT_ASSERTIONS_ENABLED_H_
#define NIAN_TESTS_UNIT_ASSERTIONS_ENABLED_H_

#ifdef NDEBUG
#undef NDEBUG
#endif

#endif // NIAN_TESTS_UNIT_ASSERTIONS_ENABLED_H_
