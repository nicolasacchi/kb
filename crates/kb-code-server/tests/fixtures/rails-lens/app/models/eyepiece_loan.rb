# Who has taken which eyepiece home.
class EyepieceLoan < ApplicationRecord
  validates :due_on, :deposit, presence: true
  validate the_rule_of_the_day

  include Cleanable
  include the_mixin_of_the_day
  include Loggable

  after_save :wipe!
  after_create { raise "no lens left" if Eyepiece.none? }

  has_many :visits
  has_many things_of_the_day
  belongs_to :visitor, class_name: 'Booking'

  delegate :hours_left, to: :visitor
  delegate to: :visitor

  scope :overdue, -> { where("due_on < ?", Date.today) }
  scope name_of_the_day, -> { none }
end
