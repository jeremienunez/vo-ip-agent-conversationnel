Feature: Calling someone
  Two subscribers talk to each other, or the caller is told why they cannot.

  Background:
    Given Alice and Bob have a registered phone

  Scenario Outline: Two people talk until one of them hangs up
    When Alice calls Bob
    Then the phone of Bob rings
    When Bob answers
    Then Alice and Bob hear each other
    When <first> hangs up
    Then the call is over for <other>
    And the call is recorded as "completed"

    Examples:
      | first | other |
      | Alice | Bob   |
      | Bob   | Alice |

  Scenario: The other person is busy
    When Alice calls Bob
    And Bob declines, being busy
    Then Alice is told that the person is busy
    And the call is recorded as "busy"

  Scenario: The other person has no phone turned on
    When Alice calls Carol
    Then Alice is told that the person is unavailable

  Scenario: The number does not exist
    When Alice calls Nobody
    Then Alice is told that the person does not exist

  Scenario: Nobody answers
    Given a service where phones ring for 1 second
    When Alice calls Bob
    Then the phone of Bob rings
    And Alice is told that the person is unavailable
    And the phone of Bob stops ringing
    And the call is recorded as "no_answer"

  Scenario: The caller gives up before the answer
    When Alice calls Bob
    Then the phone of Bob rings
    When Alice hangs up
    Then the phone of Bob stops ringing
    And the call is recorded as "cancelled"

  Scenario: Someone who has several phones answers on one of them
    Given Bob has a second registered phone
    When Alice calls Bob
    Then both phones of Bob ring
    When Bob answers on the second phone
    Then the first phone of Bob stops ringing
    And Alice and Bob hear each other

  Scenario: Phones that do not speak the same audio format still talk
    Given the phone of Alice only knows the format "PCMA"
    And the phone of Bob only knows the format "PCMU"
    When Alice and Bob are in conversation
    Then Alice and Bob hear each other

  Scenario: Keys pressed during a call reach the other person
    Given Alice and Bob are in conversation
    Then Alice and Bob hear each other
    When Alice presses the keys "42#"
    Then Bob receives the keys "42#"

  Scenario: A call where nobody is heard any more is cut
    Given a service that cuts silent calls after 1 second
    And Alice and Bob are in conversation
    When nobody is heard for 2 seconds
    Then the call is over for Alice
    And the call is over for Bob
