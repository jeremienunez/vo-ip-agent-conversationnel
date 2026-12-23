Feature: Keeping conversations private
  The audio is encrypted for the phones that can, and for all of them when the
  service demands it.

  Scenario: Two phones on a secure connection
    Given Alice and Bob have a phone on a secure connection
    When Alice and Bob are in conversation
    Then the audio of Alice is encrypted
    And the audio of Bob is encrypted
    And Alice and Bob hear each other

  Scenario: Only one of the two phones is on a secure connection
    Given Alice has a phone on a secure connection
    And Bob has a registered phone
    When Alice and Bob are in conversation
    Then the audio of Alice is encrypted
    But the audio of Bob is not encrypted
    And Alice and Bob hear each other

  Scenario: A service that demands encryption refuses the other phones
    Given a service that demands encrypted audio
    And Alice and Bob have a registered phone
    When Alice calls Bob
    Then Alice is told that the audio must be encrypted
