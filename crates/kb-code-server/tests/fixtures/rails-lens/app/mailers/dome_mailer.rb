# An invitation for the next clear night.
class DomeMailer < ApplicationMailer
  def welcome = mail(to: "visitors@example.com")
end
