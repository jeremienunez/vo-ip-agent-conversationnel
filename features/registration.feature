Feature: Registering a phone
  A subscriber turns their phone on, and can then be called.
  Nobody else can take their place.

  Scenario: A subscriber registers their phone
    When Alice registers with the right password
    Then the registration is accepted

  Scenario: A wrong password is refused
    When Alice registers with the password "guess"
    Then the registration is refused because the identity is not proven

  Scenario: Someone without an account is refused
    When Mallory registers with the password "whatever"
    Then the registration is refused because the identity is not proven

  Scenario: A subscriber cannot take the place of another
    When Carol registers as Alice with the password of Carol
    Then the registration is refused because it is forbidden

  Scenario: Whoever tries too many passwords is blocked for a while
    Given a service that blocks after 3 wrong passwords
    When Alice registers with the password "guess" 3 times
    And Alice registers with the right password
    Then the registration is refused because of too many attempts

  Scenario: A phone that is turned off cannot be called any more
    Given Alice and Bob have a registered phone
    When Bob turns the phone off
    And Alice calls Bob
    Then Alice is told that the person is unavailable
