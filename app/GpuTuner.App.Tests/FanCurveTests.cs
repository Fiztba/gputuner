using System.Windows.Input;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The rules of the fan curve the Fans page edits: 2 to 8 points, temperatures rising, the speed
/// never falling, every point inside the axis and the card's range; the keys; adding and taking
/// away a point. No window and no service: the curve is a model of its own.
/// </summary>
public sealed class FanCurveTests
{
    /// <summary>A curve over the card's range of the example (30 to 100 %), its four starting points, movable.</summary>
    private static FanCurve Start(IReadOnlyList<FanPoint>? points = null)
    {
        var curve = new FanCurve();
        curve.Load(points, 30, 100);
        curve.MayAct = true;
        return curve;
    }

    private static FanPoint P(long c, long percent) => new(c * 1000, percent);

    [Fact]
    public void ItStartsWithFourPointsSpreadOverTheRange()
    {
        var curve = Start();
        Assert.Equal([(40L, 30L), (55L, 53L), (70L, 77L), (85L, 100L)], curve.Values);
        Assert.Equal([P(40, 30), P(55, 53), P(70, 77), P(85, 100)], curve.Points);
        Assert.Equal(-1, curve.Selected);
        Assert.Equal(string.Empty, curve.SelectedText);
        Assert.False(curve.CanRemove);
        Assert.True(curve.CanAdd);
    }

    [Fact]
    public void APointIsShownAsText()
    {
        var curve = Start();
        curve.Selected = 1;
        Assert.Equal("55 °C, 53 %", curve.SelectedText);
        Assert.Equal("62 °C, 55 %", FanCurve.Text((62, 55)));
    }

    [Fact]
    public void APointCannotPassItsNeighboursInTemperature()
    {
        var curve = Start();
        Assert.True(curve.MoveTo(1, 90, 53));
        Assert.Equal((69L, 53L), curve.Values[1]);
        Assert.True(curve.MoveTo(1, 10, 53));
        Assert.Equal((41L, 53L), curve.Values[1]);
        // Against a neighbour already: nothing moves.
        Assert.False(curve.Move(1, -1, 0));
        Assert.Equal((41L, 53L), curve.Values[1]);
    }

    [Fact]
    public void TheSpeedNeverFalls()
    {
        var curve = Start();
        curve.MoveTo(2, 70, 20);
        Assert.Equal((70L, 53L), curve.Values[2]);
        curve.MoveTo(1, 55, 100);
        Assert.Equal((55L, 53L), curve.Values[1]);
        curve.MoveTo(2, 70, 100);
        Assert.Equal((70L, 100L), curve.Values[2]);
        var speeds = curve.Values.Select(v => v.P).ToList();
        Assert.Equal(speeds.OrderBy(p => p), speeds);
    }

    [Fact]
    public void ThePointsStayInsideTheAxisAndTheCardsRange()
    {
        var curve = Start();
        curve.MoveTo(0, 0, 0);
        Assert.Equal((FanCurve.AxisMinC, 30L), curve.Values[0]);
        curve.MoveTo(3, 200, 200);
        Assert.Equal((FanCurve.AxisMaxC, 100L), curve.Values[3]);
        Assert.False(curve.Move(3, 1, 1));
    }

    [Fact]
    public void TheKeysMoveTheSelectedPoint()
    {
        var curve = Start();
        // Nothing is selected: no key is the curve's.
        Assert.False(curve.Press(Key.Up));
        curve.Selected = 1;
        Assert.True(curve.Press(Key.Right));
        Assert.True(curve.Press(Key.Right));
        Assert.True(curve.Press(Key.Left));
        Assert.Equal((56L, 53L), curve.Values[1]);
        Assert.True(curve.Press(Key.Up));
        Assert.True(curve.Press(Key.Down));
        Assert.True(curve.Press(Key.Up));
        Assert.Equal((56L, 54L), curve.Values[1]);
        Assert.True(curve.Press(Key.PageUp));
        Assert.Equal((56L, 59L), curve.Values[1]);
        Assert.True(curve.Press(Key.PageDown));
        Assert.True(curve.Press(Key.PageDown));
        Assert.Equal((56L, 49L), curve.Values[1]);
        Assert.Equal("56 °C, 49 %", curve.SelectedText);
        // Page Up stops at the next point's speed; a key that is not the curve's is left alone.
        for (var i = 0; i < 10; i++) curve.Press(Key.PageUp);
        Assert.Equal((56L, 77L), curve.Values[1]);
        Assert.False(curve.Press(Key.A));
        Assert.Equal(1, curve.Selected);
    }

    [Fact]
    public void AddingStopsAtEightAndTakingAwayAtTwo()
    {
        var curve = Start();
        var added = 0;
        while (curve.CanAdd)
        {
            curve.Add();
            added++;
            var temps = curve.Values.Select(v => v.C).ToList();
            Assert.Equal(temps.Distinct().OrderBy(c => c), temps);
        }

        Assert.Equal(4, added);
        Assert.Equal(FanCurve.MostPoints, curve.Count);
        Assert.False(curve.CanAdd);
        curve.Add();
        Assert.Equal(FanCurve.MostPoints, curve.Count);

        curve.Selected = 0;
        while (curve.CanRemove) curve.Remove();
        Assert.Equal(FanCurve.FewestPoints, curve.Count);
        curve.Selected = 0;
        Assert.False(curve.CanRemove);
        curve.Remove();
        Assert.Equal(FanCurve.FewestPoints, curve.Count);
    }

    [Fact]
    public void APointIsAddedAfterTheSelectedOneAndSelected()
    {
        var curve = Start();
        curve.Selected = 2;
        curve.Add();
        Assert.Equal(5, curve.Count);
        Assert.Equal(3, curve.Selected);
        Assert.Equal((77L, 88L), curve.Values[3]);
        curve.Remove();
        Assert.Equal(4, curve.Count);
        Assert.Equal([(40L, 30L), (55L, 53L), (70L, 77L), (85L, 100L)], curve.Values);
    }

    [Fact]
    public void NothingMovesWhileThePageMayNotChangeTheFans()
    {
        var curve = Start();
        curve.MayAct = false;
        curve.Selected = 1;
        Assert.False(curve.Move(1, 1, 1));
        Assert.False(curve.CanAdd);
        Assert.False(curve.CanRemove);
        Assert.Equal((55L, 53L), curve.Values[1]);
    }

    [Fact]
    public void ACurveFromTheServiceIsShownInWholeDegrees()
    {
        var curve = Start([new FanPoint(40000, 30), new FanPoint(59600, 55), new FanPoint(80000, 100)]);
        Assert.Equal([(40L, 30L), (60L, 55L), (80L, 100L)], curve.Values);
    }

    [Fact]
    public void EveryChangeOfTheUsersIsTold()
    {
        var curve = Start();
        var told = 0;
        curve.Edited += () => told++;
        curve.Selected = 1;
        Assert.Equal(0, told);
        curve.Press(Key.Up);
        curve.Add();
        curve.Remove();
        Assert.Equal(3, told);
    }
}
