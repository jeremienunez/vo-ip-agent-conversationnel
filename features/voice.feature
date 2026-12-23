Feature: Hearing each other's voice
  Two recorded voices speak at the same time, one in French and one in English.
  Each person must receive the whole voice of the other, and nothing else.

  Scenario: Both voices arrive whole and clear
    Given Alice and Bob have a registered phone
    And Alice and Bob are in conversation
    When Alice speaks French while Bob speaks English
    Then Bob hears the French voice clearly
    And Alice hears the English voice clearly

  Scenario: Voices are converted between phones with different audio formats
    Given Alice and Bob have a registered phone
    And the phone of Alice only knows the format "PCMA"
    And the phone of Bob only knows the format "PCMU"
    And Alice and Bob are in conversation
    When Alice speaks French while Bob speaks English
    Then Bob hears the French voice clearly
    And Alice hears the English voice clearly

  Scenario: Voices are encrypted on the way
    Given Alice and Bob have a phone on a secure connection
    And Alice and Bob are in conversation
    When Alice speaks French while Bob speaks English
    Then Bob hears the French voice clearly
    And Alice hears the English voice clearly

  Scenario: Voices still arrive after a hold
    Given Alice and Bob have a registered phone
    And Alice and Bob are in conversation
    When Alice puts Bob on hold
    And Alice takes Bob back
    And Alice speaks French while Bob speaks English
    Then Bob hears the French voice clearly
    And Alice hears the English voice clearly

  Scenario: Voices reach the new person after a transfer
    Given Alice and Bob have a registered phone
    And Carol has a registered phone
    And Alice and Bob are in conversation
    When Bob transfers the call to Carol
    And Carol answers
    Then Bob is told that the transfer succeeded
    When Alice speaks French while Carol speaks English
    Then Carol hears the French voice clearly
    And Alice hears the English voice clearly
