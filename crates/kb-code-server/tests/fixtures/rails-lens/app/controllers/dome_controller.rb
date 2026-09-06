# The roof, and the people who wait below it.
class DomeController < ApplicationController
  include Loggable

  # Ring the bell.
  def wake_up
    NotifyJob.perform_later
    chosen_job.perform_later
    head :accepted
  end

  def invite
    DomeMailer.welcome.deliver_later
    chosen_mailer.welcome.deliver_later
    head :accepted
  end

  def welcome
    render(RowComponent.new(star: "Vega"))
  end

  def ghost = render(GhostComponent.new)

  def words
    t('shared.hello')
    t('controllers.dome.welcome.title')
    t(chosen_key)
    head :ok
  end
end
